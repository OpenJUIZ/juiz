//! C ABI のブローカーの Process の口のホスト側 (docs/spec/broker-plugin-abi.md §17.4、ROS 2 ブローカー Step 8、issue #673)
//!
//! ブローカーのサーバーが Process の口を持つ (info の `"service": 1`) とき、[`CabiServicePort`] を作って System に登録する。
//!
//! - 取り込む: 起動の後に `service_imports` を 1 回呼び、一覧の各サービスを `service_open` して、その名前と型の Process を
//!   System に作る。その Process を呼ぶと `service_call` でブローカーに引数を渡し、戻り値を Process の戻り値にする
//! - 出す: この System の Process (起動より前からあるものと、後から作られたもの) ごとに `service_export` を 1 回呼ぶ。
//!   外から要求が来たら、ブローカーが渡した口 (`call`) から Process を呼ぶ。Process が消されたら `service_unexport`
//! - 止める: ハンドルをすべて閉じてから `server_stop` (CabiBroker::stop)。取り込んだ Process は残るが、呼ぶとエラー

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use juiz_sdk::anyhow::anyhow;
use juiz_sdk::broker_cabi::host::{RunningServer, ServiceCallFn, ServiceClientHandle, ServiceExportHandle};
use juiz_sdk::broker_cabi::{ProcessInfo, ServiceArgument, ServiceDecl};
use juiz_sdk::identifier::split_namespace;
use juiz_sdk::types::TypeSchema;

use crate::brokers::CoreBrokerPtr;
use crate::connections::connection_factory_impl::ConnectionFactoryImpl;
use crate::prelude::*;
use crate::processes::ProcessImpl;

/// `process_json` の `kind` (§17.2)
pub(crate) const KIND_PROCESS: &str = "process";
pub(crate) const KIND_CONTAINER_PROCESS: &str = "container_process";

#[derive(Default)]
struct PortState {
    /// 取り込んだサービスのハンドル
    clients: Vec<Arc<ServiceClientHandle>>,
    /// 取り込んで作った Process の ID。出さない (§17.4 の出すの 1)
    imported: HashSet<String>,
    /// service_export を呼んだ Process の ID → ハンドル (ブローカーが出さなければ None)
    exports: HashMap<String, Option<ServiceExportHandle>>,
}

/// C ABI のブローカーの Process の口。CabiBroker が起動したときに作り、CoreStore の service_ports に登録する
pub struct CabiServicePort {
    key: String,
    type_name: String,
    server: Arc<Mutex<Option<RunningServer>>>,
    closed: AtomicBool,
    state: Mutex<PortState>,
}

impl CabiServicePort {
    pub(crate) fn new(key: String, type_name: String, server: Arc<Mutex<Option<RunningServer>>>) -> Arc<Self> {
        Arc::new(CabiServicePort {
            key,
            type_name,
            server,
            closed: AtomicBool::new(false),
            state: Mutex::new(PortState::default()),
        })
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, PortState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// 取り込みを済ませ、もうある Process を出し、System に登録する (§17.4)。CoreBroker のロックを取る
    pub(crate) fn attach(self: &Arc<Self>, core_broker: &CoreBrokerPtr) -> JuizResult<()> {
        let mut cb = core_broker.lock_mut()?;
        let worker = cb.worker_mut();
        self.import_services(worker);
        let processes: Vec<ProcessPtr> = worker.store().processes.objects().values().cloned().collect();
        for p in processes.iter() {
            self.on_process_created(p, KIND_PROCESS);
        }
        let cps: Vec<ProcessPtr> = worker.store().container_processes.objects().values().cloned().collect();
        for p in cps.iter() {
            self.on_process_created(p, KIND_CONTAINER_PROCESS);
        }
        worker.store_mut().service_ports.push(self.clone());
        Ok(())
    }

    fn import_services(self: &Arc<Self>, worker: &mut crate::core::CoreWorker) {
        let decls = {
            let server = self.server.lock().unwrap_or_else(|e| e.into_inner());
            let Some(server) = server.as_ref() else {
                return;
            };
            match server.service_imports() {
                Ok(d) => d,
                Err(e) => {
                    log::error!("{}: reading the services to import failed. {e:#}", self.key);
                    return;
                }
            }
        };
        for decl in decls {
            if let Err(e) = self.import_service(worker, &decl) {
                log::error!("{}: service '{}' is not imported. {e:#}", self.key, decl.name);
            }
        }
    }

    fn import_service(self: &Arc<Self>, worker: &mut crate::core::CoreWorker, decl: &ServiceDecl) -> JuizResult<()> {
        let manifest = self.import_manifest(decl)?;
        let id = manifest.identifier()?;
        id.validate()?;
        worker.store().processes.check_not_registered(&id.to_string())?;
        let client = {
            let server = self.server.lock().unwrap_or_else(|e| e.into_inner());
            let Some(server) = server.as_ref() else {
                return Ok(());
            };
            server.service_open(decl)?
        };
        let Some(client) = client else {
            log::debug!("{}: the broker does not open service '{}'", self.key, decl.name);
            return Ok(());
        };
        let client = Arc::new(client);
        let body = service_body(self.key.clone(), decl, client.clone());
        let p = ProcessPtr::new(ProcessImpl::new_from_clousure_ref(manifest, body, Box::new(ConnectionFactoryImpl::new()))?);
        let id = p.identifier().to_string();
        worker.store_mut().processes.register(&id, p)?;
        log::info!("{}: service '{}' is imported as process {id}", self.key, decl.name);
        let mut st = self.lock_state();
        st.clients.push(client);
        st.imported.insert(id);
        Ok(())
    }

    /// 取り込むサービスの Process の manifest (§17.2)。language はブローカーの種類名
    fn import_manifest(&self, decl: &ServiceDecl) -> JuizResult<ProcessManifest> {
        let (namespace, short_name) = split_namespace(&decl.name);
        let mut m = ProcessManifest::new(&decl.type_name)
            .name(&short_name)
            .namespace(&namespace)
            .description(&decl.description)
            .language(&self.type_name);
        for a in decl.arguments.iter() {
            m = m.add_arg(argument_of(a)?);
        }
        let output = match decl.output_schema.as_ref() {
            None | Some(Value::Null) => None,
            Some(v) => Some(schema_of(v)?),
        };
        m.set_output_schema(output)
    }

    /// この System の Process ができた (§17.4 の出すの 1)。ブローカーに渡す
    pub(crate) fn on_process_created(&self, p: &ProcessPtr, kind: &str) {
        if self.is_closed() {
            return;
        }
        let id = p.identifier().to_string();
        {
            let st = self.lock_state();
            if st.imported.contains(&id) || st.exports.contains_key(&id) {
                return;
            }
        }
        let info = match process_info(p, kind) {
            Ok(i) => i,
            Err(e) => {
                log::error!("{}: process {id} is not passed to the broker. {e:#}", self.key);
                return;
            }
        };
        let call = export_call(self.key.clone(), p.clone());
        let handle = {
            let server = self.server.lock().unwrap_or_else(|e| e.into_inner());
            match server.as_ref().map(|s| s.service_export(&info, call)) {
                Some(Ok(h)) => h,
                None => None,
                Some(Err(e)) => {
                    log::error!("{}: process '{}' is not exported. {e:#}", self.key, info.name);
                    None
                }
            }
        };
        if handle.is_some() {
            log::info!("{}: process '{}' is exported", self.key, info.name);
        }
        self.lock_state().exports.insert(id, handle);
    }

    /// この System の Process が消された (§17.4 の出すの 2)
    pub(crate) fn on_process_removed(&self, id: &str) {
        let h = self.lock_state().exports.remove(id);
        if let Some(Some(h)) = h {
            h.close();
            log::info!("{}: process '{}' is no longer exported", self.key, h.name());
        }
    }

    /// 出すのと取り込むのをやめる (§17.4 の止める)。server_stop の前に呼ぶ
    pub(crate) fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let st = std::mem::take(&mut *self.lock_state());
        for (_, h) in st.exports {
            if let Some(h) = h {
                h.close();
            }
        }
        for c in st.clients {
            c.close();
        }
    }
}

fn schema_of(v: &Value) -> JuizResult<TypeSchema> {
    let s: TypeSchema =
        serde_json::from_value(v.clone()).map_err(|e| anyhow!("the schema is not a type reference ({e})"))?;
    s.validate().map_err(juiz_sdk::types::type_error)?;
    Ok(s)
}

/// 型の無い引数の type_name は既定値の形から決める
fn untyped_argument_type(default: &Value) -> ArgumentType {
    match default {
        Value::Bool(_) => ArgumentType::Bool,
        Value::Number(n) if n.is_i64() || n.is_u64() => ArgumentType::Int,
        Value::Number(_) => ArgumentType::Float,
        Value::String(_) => ArgumentType::String,
        Value::Array(_) => ArgumentType::Array,
        _ => ArgumentType::Object,
    }
}

fn argument_of(a: &ServiceArgument) -> JuizResult<ArgumentManifest> {
    let m = match a.schema.as_ref() {
        None | Some(Value::Null) => {
            ArgumentManifest::new(untyped_argument_type(&a.default), &a.name, "".into(), a.default.clone())
        }
        Some(v) => ArgumentManifest::new_typed(&a.name, schema_of(v)?, a.default.clone())?,
    };
    Ok(m.description(&a.description))
}

/// 取り込んだサービスの Process の本体 (§17.4 の取り込むの 3)。引数を MessagePack の辞書にして service_call を呼ぶ
fn service_body(
    key: String,
    decl: &ServiceDecl,
    client: Arc<ServiceClientHandle>,
) -> Arc<dyn Fn(CapsuleMap) -> JuizResult<Capsule> + 'static> {
    let names: Vec<String> = decl.arguments.iter().map(|a| a.name.clone()).collect();
    let service = decl.name.clone();
    Arc::new(move |args: CapsuleMap| -> JuizResult<Capsule> {
        let mut map = serde_json::Map::new();
        for n in names.iter() {
            let Ok(c) = args.get(n) else { continue };
            if c.is_image().unwrap_or(false) {
                return Err(anyhow!("{key}: service '{service}': argument '{n}' is an image, which can not be passed to a service"));
            }
            let v = c.lock_as_value(|v| v.clone())?;
            map.insert(n.clone(), v);
        }
        let bytes = rmp_serde::to_vec(&Value::Object(map))
            .map_err(|e| anyhow!("{key}: service '{service}': the arguments can not be MessagePack ({e})"))?;
        let reply = client
            .call(&bytes)
            .map_err(|f| anyhow!("{key}: service '{service}' failed. {}", f.message))?;
        let v: Value = rmp_serde::from_slice(&reply)
            .map_err(|e| anyhow!("{key}: service '{service}': the reply is not readable MessagePack ({e})"))?;
        Ok(Capsule::from(v))
    })
}

/// service_export に渡す Process の JSON (§17.2)
fn process_info(p: &ProcessPtr, kind: &str) -> JuizResult<ProcessInfo> {
    let m = p.lock()?.profile()?.into_manifest();
    let short_name = m.name.clone().unwrap_or_default();
    let name = if m.namespace.is_empty() { short_name.clone() } else { format!("{}/{short_name}", m.namespace) };
    let arguments = m
        .arguments
        .iter()
        .map(|a| -> JuizResult<ServiceArgument> {
            Ok(ServiceArgument {
                name: a.name.clone(),
                schema: a.effective_schema().as_ref().map(serde_json::to_value).transpose()?,
                default: a.default.clone(),
                description: a.description.text.clone(),
            })
        })
        .collect::<JuizResult<Vec<_>>>()?;
    Ok(ProcessInfo {
        name,
        namespace: m.namespace.clone(),
        short_name,
        type_name: m.type_name.clone(),
        identifier: p.identifier().to_string(),
        kind: kind.to_owned(),
        arguments,
        output_schema: m.output_schema.as_ref().map(serde_json::to_value).transpose()?,
    })
}

/// 出した Process の呼び出し口 (§17.4 の出すの 3)。プラグインのスレッドから呼ばれる
fn export_call(key: String, p: ProcessPtr) -> Arc<ServiceCallFn> {
    let p = Mutex::new(p);
    Arc::new(move |args: &[u8]| -> Result<Vec<u8>, String> {
        let p = p.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let id = p.identifier().to_string();
        let v: Value = rmp_serde::from_slice(args).map_err(|e| format!("the arguments are not readable MessagePack ({e})"))?;
        let v = match v {
            Value::Object(m) => Value::Object(m),
            Value::Null => Value::Object(Default::default()),
            other => return Err(format!("the arguments must be a map ({other})")),
        };
        let cm = CapsuleMap::try_from(v).map_err(|e| format!("{e:#}"))?;
        let r = p.lock().map_err(|e| format!("{e:#}"))?.call(cm).map_err(|e| {
            log::debug!("{key}: calling the exported process {id} failed. {e:#}");
            format!("{e:#}")
        })?;
        if r.is_image().unwrap_or(false) {
            return Err("the process returned an image, which can not be passed as a service reply".to_owned());
        }
        let bytes = r
            .lock_as_value(rmp_serde::to_vec)
            .map_err(|e| format!("{e:#}"))?
            .map_err(|e| format!("the return value can not be MessagePack ({e})"))?;
        Ok(bytes)
    })
}

/// CoreWorker から: Process ができたことを口に知らせる
pub(crate) fn notify_created(ports: &[Arc<CabiServicePort>], p: &ProcessPtr, kind: &str) {
    for port in ports.iter().filter(|p| !p.is_closed()) {
        port.on_process_created(p, kind);
    }
}

/// CoreWorker から: Process が消されたことを口に知らせる
pub(crate) fn notify_removed(ports: &[Arc<CabiServicePort>], id: &str) {
    for port in ports.iter().filter(|p| !p.is_closed()) {
        port.on_process_removed(id);
    }
}
