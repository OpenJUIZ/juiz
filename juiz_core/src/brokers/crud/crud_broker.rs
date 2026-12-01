use super::super::core_broker::CoreBrokerPtr;
use super::crud_callback_container::{
    create_callback_container, delete_callback_container, read_callback_container,
    update_callback_container, ClassCallbackContainerType,
};
use crate::prelude::*;
use crate::telemetry::{self, BrokerMethod, BrokerRequest, BrokerSpan, TraceContext};
use juiz_sdk::anyhow::anyhow;
use juiz_sdk::manifests::BrokerIdentifier;
use std::net::SocketAddr;
use std::sync::Arc;

//#[derive(Debug)]
pub struct CRUDBroker {
    core_broker: CoreBrokerPtr,
    identifier: BrokerIdentifier,
    _name: String,
    _type_name: String,
    manifest: Value,
    dispatcher: CRUDDispatcher,
    is_started: bool,
    start_error: Option<String>,
    profile: BrokerProfile,
}

fn _resource_name_to_cls_and_id<'a>(
    resource_name: &'a str,
    _params: &Vec<String>,
) -> JuizResult<(&'a str, Identifier)> {
    let mut split = resource_name.split('/');
    let class_name = split.next().ok_or(anyhow!(
        JuizError::CRUDBrokerGivenResourseNameHasNoClassNameError {
            resource_name: resource_name.to_string()
        }
    ))?;
    Ok((class_name, "".to_string()))
}

impl CRUDBroker {
    pub fn new(core_broker: CoreBrokerPtr, manifest: Value) -> JuizResult<CRUDBroker> {
        let broker_name = manifest
            .as_object()
            .unwrap()
            .get("name")
            .unwrap()
            .as_str()
            .unwrap();
        let broker_type = manifest
            .as_object()
            .unwrap()
            .get("type_name")
            .unwrap()
            .as_str()
            .unwrap();
        // ブローカー自身も core に属するオブジェクトなので、他のオブジェクトと同じく
        // core://core/broker/{name}::{type_name} で識別する (issue #35)
        let profile = BrokerProfile::new(broker_name, broker_type, "core", "core", "");
        let id = BrokerIdentifier::new(broker_name, broker_type, "core", "core");
        Ok(CRUDBroker {
            dispatcher: CRUDDispatcher::new(core_broker.clone()),
            core_broker,
            identifier: id,
            _type_name: broker_type.to_owned(),
            _name: broker_name.to_owned(),
            manifest,
            is_started: false,
            start_error: None,
            profile,
        })
    }

    pub fn name(&self) -> String {
        self._name.clone()
    }

    pub fn type_name(&self) -> String {
        self._type_name.clone()
    }

    pub fn is_started(&self) -> bool {
        self.is_started
    }

    pub fn set_started(&mut self) -> () {
        self.is_started = true;
    }

    pub fn clear_started(&mut self) -> () {
        self.is_started = false;
    }

    /// 起動に失敗したことを記録する。`wait_until_started` はこの理由をエラーにして返す (issue #392)
    pub fn set_start_failed(&mut self, reason: String) -> () {
        self.start_error = Some(reason);
    }

    /// 起動の失敗の理由 ([`CRUDBroker::set_start_failed`])
    pub fn start_error(&self) -> Option<String> {
        self.start_error.clone()
    }

    pub fn identifier(&self) -> BrokerIdentifier {
        self.identifier.clone()
    }

    pub fn profile(&self) -> BrokerProfile {
        self.profile.clone()
    }

    pub fn manifest(&self) -> Value {
        self.manifest.clone()
    }

    pub fn update_broker_name(&mut self, name: &str) -> JuizResult<()> {
        log::trace!("update_broker_name({name}) called");
        self._name = name.to_owned();
        self.manifest
            .as_object_mut()
            .unwrap()
            .insert("name".to_owned(), name.into());
        let broker_name = self
            .manifest
            .as_object()
            .unwrap()
            .get("name")
            .unwrap()
            .as_str()
            .unwrap();
        let broker_type = self
            .manifest
            .as_object()
            .unwrap()
            .get("type_name")
            .unwrap()
            .as_str()
            .unwrap();
        self.identifier = BrokerIdentifier::new(broker_name, broker_type, "core", "core");
        // profile も新しい名前にそろえる。CoreStore はこの profile を登録するので、
        // 古い名前(設定時の 0.0.0.0:8000 など)が残るとマスターに誤った住所を伝えてしまう (issue #55)
        self.profile.name = broker_name.to_owned();
        Ok(())
    }

    /// OpenAPI の `components.schemas` に足す型と Factory の引数・戻り値のスキーマ (issue #197)
    pub fn openapi_components(&self) -> JuizResult<serde_json::Map<String, Value>> {
        let factories = self.core_broker.lock()?.worker().factory_manifests()?;
        // Transformations の API の型 (juiz_std.geometry、issue #370) も載せる
        let mut extra = crate::transformations::api_types::transformations_type_schemas()?;
        // Container の 3D モデルのモデル情報の型 (juiz_std.model、docs/spec/container-model.md §8)
        extra.extend(crate::models::container_model_type_schemas()?);
        Ok(crate::types::openapi::openapi_components(&factories, &extra))
    }

    pub fn reserve_master_broker(&mut self, master_info: Value) -> JuizResult<bool> {
        log::trace!("reserve_master_broker({master_info:}) called");
        self.core_broker
            .lock_mut()?
            .reserve_master_broker(master_info)
    }

    /// 要求を処理する [`CRUDDispatcher`] を取り出す (issue #356)。
    ///
    /// Process の実行は時間がかかることがあるので、ブローカーは `Mutex<CRUDBroker>` のロックの中で
    /// 要求を処理してはいけない。ロックの中ではこれを取り出すだけにして、ロックを外してから
    /// `CRUDDispatcher` で処理する。そうしないと別の Process への同時の呼び出しまで 1 本ずつになる。
    pub fn dispatcher(&self) -> CRUDDispatcher {
        self.dispatcher.clone()
    }

    pub fn on_value_request(&self, val: Value, opt_requesting_host_addr: Option<SocketAddr>) -> JuizResult<CapsulePtr> {
        self.dispatcher.on_value_request(val, opt_requesting_host_addr)
    }

    pub fn on_capsule_map_request(&self, cp: CapsuleMap, opt_requesting_host_addr: Option<SocketAddr>) -> JuizResult<CapsulePtr> {
        self.dispatcher.on_capsule_map_request(cp, opt_requesting_host_addr)
    }

    pub fn create_class(&self, class_name: &str, function_name: &str, args: CapsuleMap) -> JuizResult<CapsulePtr> {
        self.dispatcher.create_class(class_name, function_name, args)
    }

    pub fn read_class(&self, class_name: &str, function_name: &str, args: CapsuleMap) -> JuizResult<CapsulePtr> {
        self.dispatcher.read_class(class_name, function_name, args)
    }

    pub fn update_class(&self, class_name: &str, function_name: &str, args: CapsuleMap) -> JuizResult<CapsulePtr> {
        self.dispatcher.update_class(class_name, function_name, args)
    }

    pub fn delete_class(&self, class_name: &str, function_name: &str, args: CapsuleMap) -> JuizResult<CapsulePtr> {
        self.dispatcher.delete_class(class_name, function_name, args)
    }

    pub fn read_class_value2cap(&self, class_name: &str, function_name: &str, args: Value) -> JuizResult<CapsulePtr> {
        self.dispatcher.read_class_value2cap(class_name, function_name, args)
    }

    pub fn update_class_value2cap(&self, class_name: &str, function_name: &str, args: Value) -> JuizResult<CapsulePtr> {
        self.dispatcher.update_class_value2cap(class_name, function_name, args)
    }

    pub fn delete_class_value2cap(&self, class_name: &str, function_name: &str, args: Value) -> JuizResult<CapsulePtr> {
        self.dispatcher.delete_class_value2cap(class_name, function_name, args)
    }
}

/// CRUD の要求を、コールバックの表に従って CoreBroker の処理へ振り分ける (issue #356)。
///
/// 中身は `Arc` と `CoreBrokerPtr` だけなので clone は安い。`Mutex<CRUDBroker>` の外で使える。
#[derive(Clone)]
pub struct CRUDDispatcher {
    core_broker: CoreBrokerPtr,
    callbacks: Arc<CRUDCallbacks>,
}

struct CRUDCallbacks {
    create: ClassCallbackContainerType,
    read: ClassCallbackContainerType,
    update: ClassCallbackContainerType,
    delete: ClassCallbackContainerType,
}

impl CRUDDispatcher {
    /// `container/model` のモデルの中身とモデル情報 (docs/spec/container-model.md §6.2)。
    /// HTTP ブローカーが生のバイト列で返すために、JSON (base64) を通さずに取り出す
    pub fn container_model_data(
        &self,
        identifier: &str,
    ) -> JuizResult<crate::models::ContainerModelData> {
        self.core_broker.lock()?.container_model_data(identifier)
    }

    /// `container/model_info` (§6.1)。304 の判定に使う
    pub fn container_model_info(&self, identifier: &str) -> JuizResult<Value> {
        self.core_broker.lock()?.container_model_info_impl(identifier)
    }

    /// ブローカーが要求を受けたときの SERVER span を始める (docs/spec/telemetry.md §6.6)。
    /// 持っている間に振り分けた処理 (Process の呼び出しなど) は、この span の子になる。
    /// `remote` は要求から読んだ文脈 (§7)
    pub fn server_span(
        &self,
        broker_type: &str,
        method: BrokerMethod,
        class_name: &str,
        function_name: &str,
        identifier: Option<&str>,
        remote: TraceContext,
    ) -> BrokerSpan {
        let req = BrokerRequest {
            broker_type,
            method,
            class_name,
            function_name,
            identifier,
        };
        telemetry::broker_server_span(
            &req,
            || {
                let callbacks = match method {
                    BrokerMethod::Create => &self.callbacks.create,
                    BrokerMethod::Read => &self.callbacks.read,
                    BrokerMethod::Update => &self.callbacks.update,
                    BrokerMethod::Delete => &self.callbacks.delete,
                };
                callbacks
                    .get(class_name)
                    .is_some_and(|c| c.contains_key(function_name))
            },
            remote,
        )
    }

    /// フレームで届いた要求 (param に method_name・class_name・function_name を持つ CapsuleMap) を、
    /// SERVER span の中で振り分ける (docs/spec/telemetry.md §6.6・§7.3)。
    ///
    /// `remote` はフレームの `trace` から読んだ文脈。`localize` は自分宛ての識別子を直すなどの前処理で、
    /// span の `juiz.target.id` には直す前の (届いたままの) 識別子を書く (HTTP と同じ)。
    /// method_name が無い・知らない名前なら span を作らずに振り分け (エラーになる) に回す
    pub fn on_traced_request(
        &self,
        broker_type: &str,
        mut cp: CapsuleMap,
        opt_requesting_host_addr: Option<SocketAddr>,
        remote: TraceContext,
        localize: impl FnOnce(&mut CapsuleMap),
    ) -> JuizResult<CapsulePtr> {
        let method = cp
            .get_param("method_name")
            .and_then(|m| BrokerMethod::from_name(m));
        let span = method.map(|method| {
            let name = |k: &str| cp.get_param(k).map(String::as_str);
            self.server_span(
                broker_type,
                method,
                name("class_name").unwrap_or_default(),
                name("function_name").unwrap_or_default(),
                name("identifier"),
                remote,
            )
        });
        localize(&mut cp);
        let result = self.on_capsule_map_request(cp, opt_requesting_host_addr);
        if let Some(span) = &span {
            span.record(&result);
        }
        result
    }

    fn new(core_broker: CoreBrokerPtr) -> Self {
        CRUDDispatcher {
            core_broker,
            callbacks: Arc::new(CRUDCallbacks {
                create: create_callback_container(),
                read: read_callback_container(),
                update: update_callback_container(),
                delete: delete_callback_container(),
            }),
        }
    }

    fn on_update(
        &self,
        class_name: &str,
        function_name: &str,
        cp: CapsuleMap,
        opt_remote_addr: Option<SocketAddr>,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("on_update({cp:?}) called");
        if class_name == "system" && function_name == "add_mastersystem" {
            if let Some(remote_addr) = opt_remote_addr {
                let remote_addr_str = remote_addr.to_string();
                let _r = match cp.get("profile") {
                    Ok(capsule_ptr) => capsule_ptr.lock_modify_as_value(|v| {
                        match v
                            .as_object_mut()
                            .unwrap()
                            .get_mut("subsystem")
                            .unwrap()
                            .as_object_mut()
                        {
                            Some(obj) => {
                                let broker_name =
                                    obj.get("broker_name").unwrap().as_str().unwrap().to_owned();
                                let broker_tokens = broker_name.split(":").collect::<Vec<&str>>();
                                let port_str = broker_tokens.get(1).unwrap();
                                let remote_tokens =
                                    remote_addr_str.split(":").collect::<Vec<&str>>();
                                let addr_str = (*remote_tokens.get(0).unwrap()).to_owned();
                                let new_broker_name = addr_str + ":" + port_str;
                                obj.insert("broker_name".to_owned(), jvalue!(new_broker_name));
                            }
                            None => todo!(),
                        }
                    }),
                    Err(_) => todo!(),
                };
            }
        }
        let retval = self.update_class(class_name, function_name, cp);
        // 戻り値は画像のこともあるので中身は出さない (Debug で画素を全部書くと 720p で数十 ms かかる)
        log::trace!("on_update({class_name}, {function_name}) finished (ok={})", retval.is_ok());

        return retval;
    }

    pub fn on_value_request(
        &self,
        val: Value,
        opt_requesting_host_addr: Option<SocketAddr>,
    ) -> JuizResult<CapsulePtr> {
        self.on_capsule_map_request(val.try_into()?, opt_requesting_host_addr)
    }

    /// param の method_name (create / read / update / delete)・class_name・function_name で処理を振り分ける。
    ///
    /// フレームで受け取るブローカー (IPC) は、画像を Value にせずに CapsuleMap のまま渡す
    /// (docs/spec/large-data.md §3.2)。
    pub fn on_capsule_map_request(
        &self,
        mut cp: CapsuleMap,
        opt_requesting_host_addr: Option<SocketAddr>,
    ) -> JuizResult<CapsulePtr> {
        let param = |cp: &CapsuleMap, name: &str| -> JuizResult<String> {
            cp.get_param(name).cloned().ok_or_else(|| {
                anyhow!(JuizError::CapsuleDoesNotIncludeParamError {
                    name: name.to_owned()
                })
            })
        };
        let class_name = param(&cp, "class_name")?;
        let method_name = param(&cp, "method_name")?;
        let function_name = param(&cp, "function_name")?;
        if let Some(requesting_host_addr) = opt_requesting_host_addr {
            cp.set_param(
                "requesting_host_addr",
                requesting_host_addr.to_string().as_str(),
            );
        }
        //let (class_name, function_name, method_name, payload, param) = to_request(&val)?;
        match method_name.as_str() {
            "create" => self.create_class(class_name.as_str(), function_name.as_str(), cp),
            "delete" => self.delete_class(class_name.as_str(), function_name.as_str(), cp),
            "read" => self.read_class(class_name.as_str(), function_name.as_str(), cp),
            "update" => self.on_update(
                class_name.as_str(),
                function_name.as_str(),
                cp,
                opt_requesting_host_addr,
            ),
            _ => Err(anyhow!(JuizError::InvalidValueError {
                message: format!(
                    "broker received invalid value. Its method name is unknown ({})",
                    method_name
                )
            })),
        }
    }

    pub fn create_class(
        &self,
        class_name: &str,
        function_name: &str,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        self.call_callback(
            &self.callbacks.create,
            class_name,
            function_name,
            args,
        )
    }

    pub fn read_class_value2cap(
        &self,
        class_name: &str,
        function_name: &str,
        args: Value,
    ) -> JuizResult<CapsulePtr> {
        self.call_callback(
            &self.callbacks.read,
            class_name,
            function_name,
            args.try_into()?,
        )
    }

    pub fn update_class_value2cap(
        &self,
        class_name: &str,
        function_name: &str,
        args: Value,
    ) -> JuizResult<CapsulePtr> {
        self.call_callback(
            &self.callbacks.update,
            class_name,
            function_name,
            args.try_into()?,
        )
    }

    pub fn delete_class_value2cap(
        &self,
        class_name: &str,
        function_name: &str,
        args: Value,
    ) -> JuizResult<CapsulePtr> {
        self.call_callback(
            &self.callbacks.delete,
            class_name,
            function_name,
            args.try_into()?,
        )
    }

    pub fn read_class(
        &self,
        class_name: &str,
        function_name: &str,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        self.call_callback(
            &self.callbacks.read,
            class_name,
            function_name,
            args,
        )
    }

    pub fn update_class(
        &self,
        class_name: &str,
        function_name: &str,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        self.call_callback(
            &self.callbacks.update,
            class_name,
            function_name,
            args,
        )
    }

    pub fn delete_class(
        &self,
        class_name: &str,
        function_name: &str,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        self.call_callback(
            &self.callbacks.delete,
            class_name,
            function_name,
            args,
        )
    }

    fn call_callback(
        &self,
        cb_container: &ClassCallbackContainerType,
        class_name: &str,
        function_name: &str,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("call_callback({class_name}, {function_name}, {args})");
        cb_container.get(class_name)
        .and_then(|cbs| { cbs.get(function_name)})
        .ok_or(anyhow!(JuizError::CRUDBrokerCanNotFindFunctionError { class_name: class_name.to_owned(), function_name: function_name.to_owned()}))
        .and_then(|cb|{
            // 再帰の一覧で通ってきた System (issue #559)。CoreBroker が相手へ問い合わせるときに読む
            let via = crate::brokers::walk::via_from_args(&args)?;
            crate::brokers::walk::with_via(&via, || cb(self.core_broker.clone(), args))
        }).or_else(|e| {
            log::error!("CRUDBrokerクラスのコールバック(call_callback({class_name}, {function_name}))関数内でエラーが発生。エラーは({e})です。");
            Err(e)
        })
        // 結果のカプセルに要求の経路 (class_name / function_name) は付けない。
        // HTTP 以外のブローカーでは option がそのまま利用者に届くため (issue #277)
    }
}

impl std::fmt::Debug for CRUDBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CRUDBroker")
            .field("identifier", &self.identifier)
            .finish()
    }
}
