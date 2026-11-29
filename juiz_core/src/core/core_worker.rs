use std::{
    collections::{BTreeMap, HashMap},
    env::current_dir,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};

use juiz_sdk::{
    anyhow::{self, Context},
    connection_identifier::ConnectionIdentifier,
    connections::{ConnectionManifest, ConnectionProfile},
    manifests::ContainerIdentifier,
    manifests::{
        is_anchor_type_name, AnchorManifest, CompositeManifest, ContainerProfile,
        PoseListenerManifest, ProcessProfile, COMPOSITE_CONTAINER_TYPE_NAME,
    },
    process_identifier::ProcessIdentifier,
    utils::manifest_util::{construct_id, type_name},
};
use uuid::Uuid;

use crate::{
    connections::connection_builder::connection_builder,
    containers::{
        composite_container_new, composite_container_process_factory_create, CompositeContainer,
        ContainerProxy,
    },
    core::system_builder::register_component,
    ecs::{
        execution_context_function::ExecutionContextFunction,
        execution_context_proxy::ExecutionContextProxy,
    },
    plugin::JuizObjectPlugin,
    prelude::*,
    topics::TopicPtr,
};

use super::{
    core_store::CoreStore,
    system_builder::{
        register_container_factory, register_container_process_factory, register_process_factory,
    },
};
use juiz_sdk::anyhow::anyhow;

// #[derive(Debug)]
pub struct CoreWorker {
    store: CoreStore,
    system_uuid: Uuid,
    /// 名前で指したつなぎ先 (`name://…`) を引くときの死活の確かめ方とつなげる種類 (docs/spec/naming.md §9.1)
    naming_probe: (Arc<dyn crate::naming::ProfileProbe>, Vec<String>),
    /// 名前の解決結果 (`name://` の後ろ → (相手の pid, 種類, 名前))。相手の pid が死んだら引き直す
    name_cache: Mutex<HashMap<String, (u32, String, String)>>,
}

impl CoreWorker {
    pub fn new(uuid: Uuid, manifest: Value) -> Self {
        let store = CoreStore::new(manifest);
        // System をまたぐ Transform の循環の除外と container/pose_state の応答に使う (transformations.md §19)
        if let Err(e) = store.transformations.set_system_uuid(&uuid.to_string()) {
            log::error!("setting System UUID to Transformations failed: {e}");
        }
        CoreWorker {
            store,
            system_uuid: uuid,
            naming_probe: (
                Arc::new(crate::naming::CoreProbe),
                crate::naming::core_kinds(),
            ),
            name_cache: Mutex::new(HashMap::new()),
        }
    }

    /// この System の UUID
    pub fn system_uuid(&self) -> Uuid {
        self.system_uuid
    }

    /// 名前で指したつなぎ先を引くときの死活の確かめ方とつなげる種類を決める (docs/spec/naming.md §9.1)
    pub fn set_naming_probe(
        &mut self,
        probe: Arc<dyn crate::naming::ProfileProbe>,
        kinds: Vec<String>,
    ) {
        self.naming_probe = (probe, kinds);
    }

    /// 名前を引くときの死活の確かめ方とつなげる種類
    pub fn naming_probe(&self) -> (Arc<dyn crate::naming::ProfileProbe>, Vec<String>) {
        (self.naming_probe.0.clone(), self.naming_probe.1.clone())
    }

    /// ブローカーの種類が `name` なら、名前をこの機械の登録で引き、実際のブローカーの種類と名前にする
    /// (docs/spec/naming.md §9.1)。`name` でなければそのまま返す。
    ///
    /// 同じ名前の解決結果は使い回す。相手のプロセスがいなくなっていれば引き直す。
    pub fn resolve_broker_name(
        &self,
        broker_type_name: &str,
        broker_name: &str,
    ) -> JuizResult<(String, String)> {
        if broker_type_name != crate::naming::NAME_SCHEME {
            return Ok((broker_type_name.to_owned(), broker_name.to_owned()));
        }
        if let Ok(cache) = self.name_cache.lock() {
            if let Some((pid, t, n)) = cache.get(broker_name) {
                if crate::naming::pid_alive(*pid) {
                    return Ok((t.clone(), n.clone()));
                }
            }
        }
        let spec = crate::naming::NameSpec::parse_broker_name(broker_name)?;
        let (probe, kinds) = &self.naming_probe;
        // conf の option.naming.peers と JUIZ_NAMING_PEERS (docs/spec/naming.md §12)
        let peers = crate::naming::peers::peers_of_manifest(self.store().manifest_ref());
        let resolved = spec.resolve(probe.as_ref(), kinds, &peers)?;
        let (t, n) = resolved.type_and_name();
        log::info!("name://{broker_name} is resolved to {}", resolved.url);
        // 別の機械の pid はこの機械では確かめられないので、使い回すのは同じ機械の候補だけ
        if resolved.candidate.place.is_remote() {
            return Ok((t, n));
        }
        if let Ok(mut cache) = self.name_cache.lock() {
            cache.insert(
                broker_name.to_owned(),
                (resolved.candidate.registration.pid, t.clone(), n.clone()),
            );
        }
        Ok((t, n))
    }

    /// ID のブローカーの部分が `name://…` なら解決する。ID にはクエリ (`?ns=`・`?type=`) を書けない (§9.1)
    fn resolve_id_broker(
        &self,
        broker_type_name: &str,
        broker_name: &str,
    ) -> JuizResult<Option<(String, String)>> {
        if broker_type_name != crate::naming::NAME_SCHEME {
            return Ok(None);
        }
        if broker_name.contains('?') {
            return Err(anyhow!(JuizError::InvalidIdentifierError {
                message: format!(
                    "name://{broker_name} can not have a query in an ID. Connect with the name in 'subsystems' and write the ID with the URL of the broker"
                )
            }));
        }
        self.resolve_broker_name(broker_type_name, broker_name).map(Some)
    }

    pub fn manifest(&self) -> Value {
        self.store.manifest()
    }

    pub fn manifest_mut(&mut self) -> &mut Value {
        self.store.manifest_mut()
    }

    pub fn store(&self) -> &CoreStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut CoreStore {
        &mut self.store
    }

    pub fn get_opt_mut(&mut self) -> &mut Value {
        self.store_mut().get_opt_mut()
    }

    /// 使用中のポートにいた juiz を mastersystem として予約する。conf に mastersystem があれば予約せず false を返す
    pub fn reserve_master_broker(&mut self, master_info: Value) -> JuizResult<bool> {
        log::trace!("reserve_master_broker({master_info:}) called");
        match self.store_mut().manifest_mut().as_object_mut() {
            Some(manif) => {
                if manif.contains_key("mastersystem") {
                    log::info!("manifest already contains master system information. Reservation is skipped.");
                    return Ok(false);
                }
                log::debug!("Master system ({master_info:}) is reserved.");
                manif.insert("mastersystem".to_owned(), master_info);
            }
            None => {
                log::error!("reserve_master_broker() failed. Can not get manifest map value.");
                panic!()
            }
        }
        Ok(true)
    }

    pub fn process_from_identifier(
        &self,
        identifier: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        // println!("process_from_identifier({:?})", identifier.to_string());
        if identifier.broker_type_name == "core" {
            let p = Ok(self.store().processes.get(&identifier.to_string())?.clone());
            // println!("process_from_identifier() -> {p:?}");
            return p;
        }
        self.process_proxy_from_identifier(identifier, create_when_not_found)
    }

    pub fn process_from_typename_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        Ok(self
            .store()
            .processes
            .get(&construct_id("process", type_name, name, "core", "core"))?
            .clone())
    }

    pub fn process_proxy_from_identifier(
        &self,
        identifier: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        log::trace!("process_proxy_from_identifier({identifier}) called");
        if identifier.broker_name == "core" && identifier.broker_type_name == "core" {
            return self.process_from_identifier(identifier, create_when_not_found);
        }
        if let Some((t, n)) =
            self.resolve_id_broker(&identifier.broker_type_name, &identifier.broker_name)?
        {
            let mut id = identifier.clone();
            id.broker_type_name = t;
            id.broker_name = n;
            return self.process_proxy_from_identifier(&id, create_when_not_found);
        }
        let broker_proxy = self.broker_proxy(
            &identifier.broker_type_name,
            &identifier.broker_name,
            create_when_not_found,
        )?;
        Ok(ProcessProxy::new(
            JuizObjectClass::Process("process_proxy"),
            identifier.clone(),
            broker_proxy,
        )?)
    }

    // pub fn process_proxy_from_manifest(&mut self, manifest: ProcessManifest, create_when_not_found: bool) -> JuizResult<ProcessPtr> {
    //     //self.process_proxy_from_identifier(&id_from_manifest_and_class_name(manifest, "Process")?, create_when_not_found)
    //     self.process_proxy_from_identifier(&manifest.identifier()?, create_when_not_found)
    // }

    /// BrokerProxyを作成、もしくはキャッシュから読み出す
    ///
    /// # Arguments
    /// * `broker_type_name` -
    /// * `broker_name` -
    /// * `create_when_not_found ` -
    ///
    pub fn broker_proxy(
        &self,
        broker_type_name: &str,
        broker_name: &str,
        create_when_not_found: bool,
    ) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        log::trace!("broker_proxy({broker_type_name}, {broker_name}, {create_when_not_found})が呼ばれました。");
        // 名前で指したつなぎ先は、この機械の登録で引いた実際のブローカーにする (docs/spec/naming.md §9.1)
        if broker_type_name == crate::naming::NAME_SCHEME {
            let (t, n) = self.resolve_broker_name(broker_type_name, broker_name)?;
            return self.broker_proxy(&t, &n, create_when_not_found);
        }
        let mut type_name = broker_type_name;
        if type_name == "core" {
            type_name = "local";
        }

        // 登録時の識別子 (ObjectCore が JuizObjectClass::BrokerProxy から作る
        // core://core/broker_proxy/<name>::<type>) と同じ形で探す (issue #50)
        let identifier =
            "core://core/broker_proxy/".to_string() + broker_name + "::" + broker_type_name;
        log::debug!("【broker_proxy】broker_proxy({identifier})を探しています。");
        match self
            .store()
            .broker_proxies
            .get_with_error_ignore(&identifier)
        {
            Ok(bp) => return Ok(bp),
            Err(_) => {}
        };

        if !create_when_not_found {
            log::error!(
                "broker_proxy({broker_type_name}, {broker_name}) can not find broker_proxy."
            );
            return Err(anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: identifier
            }));
        }

        log::debug!("【broker_proxy】BrokerProxy(broker_type_name={broker_type_name}, broker_name={broker_name})が見つかりません。BrokerProxyを作成します。");
        let manifest = jvalue!({
            "type_name": type_name,
            "name": broker_name
        });
        let bf = self
            .store()
            .broker_proxies
            .factory(type_name)
            .cloned()
            .or_else(|e| {
                // conf のプラグインにも組み込みにも無い種類は、置き場所から読む (broker-plugin-abi.md §6.4 の 3)
                match crate::brokers::installed::load_installed_broker(type_name)? {
                    Some(entry) => Ok(crate::brokers::cabi::cabi_broker_proxy_factory(entry)),
                    None => Err(e),
                }
            })
            .or_else(|e| {
                // juiz broker install やプラグインで足せる種類 (zenoh など) なら案内を付ける (docs/spec/broker-plugin-abi.md §6.4)
                let e = match e.downcast_ref::<JuizError>() {
                    Some(JuizError::FactoryCanNotFoundError { .. }) => {
                        crate::brokers::builtin_broker_factories::broker_factory_not_found(
                            type_name,
                            JuizError::FactoryCanNotFoundError {
                                type_name: type_name.to_owned(),
                            },
                        )
                    }
                    _ => e,
                };
                log::error!(
                    "creating BrokerProxyFactory(type_name={type_name}) failed. Error ({e})"
                );
                Err(e)
            })?;
        let bp = juiz_lock(&bf)?
            .create_broker_proxy(self, manifest)
            .or_else(|e| {
                log::error!("creating BrokerProxy(type_name={type_name}) failed. Error ({e})");
                Err(e)
            })?;
        log::debug!("【broker_proxy】BrokerProxy(broker_type_name={broker_type_name}, broker_name={broker_name})の作成に成功しました。");
        self.store().broker_proxies.register(bp.clone())?;
        Ok(bp)
    }

    pub fn broker_proxy_from_manifest(
        &mut self,
        manifest: &Value,
        create_when_not_found: bool,
    ) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        let mut type_name = obj_get_str(manifest, "type_name")?;
        if type_name == "core" {
            type_name = "local";
        }

        let name = match obj_get_str(manifest, "name") {
            Ok(name) => name.to_string(),
            Err(_) => {
                let counter = 0;
                type_name.to_string() + counter.to_string().as_str()
            }
        };
        self.broker_proxy(type_name, name.as_str(), create_when_not_found)
    }

    /// Container を含まない Composite の Factory を作って登録する (issue #167)
    ///
    /// 子はこの juiz プロセスに登録された ProcessFactory (先に登録した Composite を含む) から探す。
    /// ProcessFactory / ContainerProcessFactory と同じ type_name があればエラーにする。
    /// スロットを持つ Composite は [`CoreWorker::register_composite_container`] で登録する。
    pub fn register_composite(
        &mut self,
        composite: &CompositeManifest,
    ) -> JuizResult<ProcessFactoryPtr> {
        log::trace!(
            "【呼出】register_composite(type_name={})",
            composite.type_name
        );
        let type_name = composite.type_name.as_str();
        if self.store().container_processes.factory(type_name).is_ok() {
            return Err(anyhow::Error::from(
                JuizError::FactoryOfSameTypeNameAlreadyExistsError {
                    type_name: type_name.to_owned(),
                },
            ));
        }
        let pf = {
            let processes = &self.store().processes;
            composite_process_factory_create(composite, |name| {
                processes.factory(name).ok().cloned()
            })?
        };
        self.store_mut()
            .processes
            .register_factory(type_name, pf.clone())?;
        log::info!("【作成】CompositeProcessFactory(type_name={type_name})");
        Ok(pf)
    }

    /// スロットを持つ Composite の Factory (CompositeContainerProcess の型) を作って登録する (issue #168)
    ///
    /// 子はこの juiz プロセスに登録された ProcessFactory (先に登録した、スロットを持たない Composite を含む)
    /// と ContainerProcessFactory から探す。
    /// ProcessFactory / ContainerProcessFactory と同じ type_name があればエラーにする。
    pub fn register_composite_container(
        &mut self,
        composite: &CompositeManifest,
    ) -> JuizResult<ContainerProcessFactoryPtr> {
        log::trace!(
            "【呼出】register_composite_container(type_name={})",
            composite.type_name
        );
        let type_name = composite.type_name.as_str();
        if self.store().processes.factory(type_name).is_ok() {
            return Err(anyhow::Error::from(
                JuizError::FactoryOfSameTypeNameAlreadyExistsError {
                    type_name: type_name.to_owned(),
                },
            ));
        }
        let cpf = {
            let store = self.store();
            composite_container_process_factory_create(composite, |name| {
                if let Ok(pf) = store.processes.factory(name) {
                    return Some(CompositeChildFactory::Process(pf.clone()));
                }
                store
                    .container_processes
                    .factory(name)
                    .ok()
                    .map(|cpf| CompositeChildFactory::ContainerProcess(cpf.clone()))
            })?
        };
        self.store_mut()
            .container_processes
            .register_factory(type_name, cpf.clone())?;
        log::info!("【作成】CompositeContainerProcessFactory(type_name={type_name})");
        Ok(cpf)
    }

    /// CompositeContainer を作って登録する (issue #168、仕様 §7.1)
    ///
    /// `slots` はスロット名 → 参照先の Container。値は ID 文字列 (`://` を含む) か名前で、
    /// 名前は `namespace` (CompositeContainer のネームスペース) から解決する (先頭 `/` は絶対)。
    /// 参照先はこの juiz プロセスの Container でなければならない。
    pub fn create_composite_container(
        &mut self,
        name: &str,
        namespace: &str,
        slots: &BTreeMap<String, String>,
    ) -> JuizResult<ContainerPtr> {
        log::trace!(
            "【呼出】create_composite_container(name={name}, namespace={namespace}, slots={slots:?})"
        );
        let id = ContainerManifest::new(COMPOSITE_CONTAINER_TYPE_NAME)
            .name(name)
            .namespace(namespace)
            .identifier()?;
        id.validate()?;
        self.store()
            .containers
            .check_not_registered(&id.to_string())?;
        let mut resolved = BTreeMap::new();
        for (slot, reference) in slots.iter() {
            let c = self
                .resolve_slot_container(namespace, reference)
                .with_context(|| {
                    format!("resolving slot '{slot}' of CompositeContainer({name})")
                })?;
            resolved.insert(slot.clone(), c);
        }
        let c = composite_container_new(name, namespace, resolved)?;
        log::info!("【作成】CompositeContainer({})", id);
        let c = self
            .store_mut()
            .containers
            .register(&id.to_string(), c)?
            .clone();
        self.store().transformations.add_container(&c, None)?;
        Ok(c)
    }

    /// スロットの参照先の Container を探す。ID 文字列か、`namespace` から解決する名前
    fn resolve_slot_container(&self, namespace: &str, reference: &str) -> JuizResult<ContainerPtr> {
        let not_found = || {
            anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: reference.to_owned(),
            })
        };
        let container = if reference.contains("://") {
            let id = ContainerIdentifier::try_from(reference.to_owned())?;
            if id.broker_type_name != "core" {
                return Err(anyhow!(JuizError::InvalidValueError {
                    message: format!(
                        "slot container must be in this juiz process, but '{reference}'"
                    ),
                }));
            }
            self.store()
                .containers
                .get(&id.to_string())
                .map_err(|_| not_found())?
                .clone()
        } else {
            let full = juiz_sdk::topic_identifier::resolve_topic_name(namespace, reference)?;
            let (ns, n) = full.rsplit_once('/').unwrap_or(("", full.as_str()));
            let found = self
                .store()
                .containers
                .objects()
                .values()
                .filter(|c| {
                    let cid = c.identifier();
                    cid.name == n && cid.namespace == ns
                })
                .cloned()
                .collect::<Vec<ContainerPtr>>();
            match found.len() {
                0 => return Err(not_found()),
                1 => found[0].clone(),
                _ => {
                    return Err(anyhow!(JuizError::InvalidValueError {
                        message: format!(
                            "slot container name '{reference}' is ambiguous. Use the identifier instead."
                        ),
                    }))
                }
            }
        };
        if container.identifier().type_name == COMPOSITE_CONTAINER_TYPE_NAME {
            return Err(anyhow!(JuizError::InvalidValueError {
                message: format!(
                    "slot container must not be a {COMPOSITE_CONTAINER_TYPE_NAME} ('{reference}')"
                ),
            }));
        }
        Ok(container)
    }

    /// `id` の Container をスロットで参照している CompositeContainer の ID
    fn composite_containers_referring_to(
        &self,
        id: &ContainerIdentifier,
    ) -> JuizResult<Vec<String>> {
        let mut ids = Vec::new();
        for c in self.store().containers.objects().values() {
            if c.identifier().type_name != COMPOSITE_CONTAINER_TYPE_NAME {
                continue;
            }
            let guard = c.lock()?;
            if let Some(cc) = guard.downcast_ref::<CompositeContainer>() {
                if cc.refers_to(id) {
                    ids.push(c.identifier().into());
                }
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// Composite の Factory を登録し、その manifest を返す (issue #171)
    ///
    /// スロット (`containers`) が無ければ [`CoreWorker::register_composite`]、あれば
    /// [`CoreWorker::register_composite_container`] で登録する。conf の `composites:` と API の composite/create で使う。
    pub fn register_composite_any(
        &mut self,
        composite: &CompositeManifest,
    ) -> JuizResult<ProcessManifest> {
        if composite.containers.is_empty() {
            self.register_composite(composite)?.lock()?.manifest()
        } else {
            self.register_composite_container(composite)?
                .lock()?
                .manifest()
        }
    }

    /// 登録済みの Composite の Factory の型名 (スロットの有無を問わず、名前順。issue #171)
    pub fn composite_type_names(&self) -> JuizResult<Vec<String>> {
        Ok(self
            .composite_manifests()?
            .into_iter()
            .map(|m| m.type_name)
            .collect())
    }

    /// 型の登録所 (issue #193)。登録済みの Factory (Process・ContainerProcess・Composite) の
    /// manifest にある引数と戻り値の型から作るので、Factory を足し外しすれば中身も変わる
    pub fn type_registry(&self) -> JuizResult<crate::types::TypeRegistry> {
        let mut registry = crate::types::TypeRegistry::new();
        for pf in self.store().processes.factories().values() {
            registry.add_manifest(&pf.lock()?.manifest()?);
        }
        for cpf in self.store().container_processes.factories().values() {
            registry.add_manifest(&cpf.lock()?.manifest()?);
        }
        // Transformations の API の引数・戻り値の型 (juiz_std.geometry、issue #370)
        for s in crate::transformations::api_types::transformations_type_schemas()? {
            registry.add_schema(&s, crate::transformations::api_types::TRANSFORMATIONS_TYPE_USER)?;
        }
        // Container の 3D モデルのモデル情報の型 (juiz_std.model、docs/spec/container-model.md §8)
        for s in crate::models::container_model_type_schemas()? {
            registry.add_schema(&s, crate::models::CONTAINER_MODEL_TYPE_USER)?;
        }
        // ブローカーが取り込んだ Topic の型 (docs/spec/broker-plugin-abi.md §16.6)。止まったブローカーの分は載せない
        for port in self.store().topic_ports.iter().filter(|p| !p.is_closed()) {
            for (name, s) in port.imported_types() {
                if let Err(e) = registry.add_schema(&s, &format!("topic:{name}")) {
                    log::warn!("TypeRegistry: type {} of topic {name} is skipped ({e})", s.name);
                }
            }
        }
        Ok(registry)
    }

    /// 登録済みの Factory の種類 (`process` / `container_process`) と manifest (種類・型名の順、issue #197)
    pub fn factory_manifests(&self) -> JuizResult<Vec<crate::types::openapi::FactoryManifest>> {
        let mut out = Vec::new();
        for pf in self.store().processes.factories().values() {
            out.push(("process", pf.lock()?.manifest()?));
        }
        for cpf in self.store().container_processes.factories().values() {
            out.push(("container_process", cpf.lock()?.manifest()?));
        }
        out.sort_by(|(k1, m1), (k2, m2)| (k1, &m1.type_name).cmp(&(k2, &m2.type_name)));
        Ok(out)
    }

    /// 登録済みの Composite の Factory の manifest (型名の順)
    fn composite_manifests(&self) -> JuizResult<Vec<ProcessManifest>> {
        let mut manifests = Vec::new();
        for pf in self.store().processes.factories().values() {
            let m = pf.lock()?.manifest()?;
            if m.composition.is_some() {
                manifests.push(m);
            }
        }
        for cpf in self.store().container_processes.factories().values() {
            let m = cpf.lock()?.manifest()?;
            if m.composition.is_some() {
                manifests.push(m);
            }
        }
        manifests.sort_by(|a, b| a.type_name.cmp(&b.type_name));
        Ok(manifests)
    }

    /// Composite の Factory の manifest (issue #171)。Composite でない Factory なら [`JuizError::NotCompositeError`]
    pub fn composite_manifest(&self, type_name: &str) -> JuizResult<ProcessManifest> {
        let manifest = match self.store().processes.factory(type_name) {
            Ok(pf) => pf.lock()?.manifest()?,
            Err(_) => self
                .store()
                .container_processes
                .factory(type_name)?
                .lock()?
                .manifest()?,
        };
        if manifest.composition.is_none() {
            return Err(anyhow!(JuizError::NotCompositeError {
                type_name: type_name.to_owned(),
            }));
        }
        Ok(manifest)
    }

    /// Composite の Factory の登録を外し、その manifest を返す (issue #171)
    ///
    /// その型のインスタンス (Process / ContainerProcess) があるか、他の Composite が子として使っていれば
    /// [`JuizError::CompositeInUseError`]。先にそちらを消す。Composite でない Factory は消せない。
    pub fn deregister_composite(&mut self, type_name: &str) -> JuizResult<ProcessManifest> {
        log::trace!("【呼出】deregister_composite(type_name={type_name})");
        let manifest = self.composite_manifest(type_name)?;
        let mut used_by = Vec::new();
        let store = self.store();
        for p in store
            .processes
            .objects()
            .values()
            .chain(store.container_processes.objects().values())
        {
            if p.lock()?.profile()?.type_name == type_name {
                used_by.push(p.identifier().to_string());
            }
        }
        used_by.sort();
        for m in self.composite_manifests()? {
            if let Some(composition) = m.composition.as_ref() {
                if m.type_name != type_name && composite_node_uses(&composition.body, type_name) {
                    used_by.push(format!("Composite({})", m.type_name));
                }
            }
        }
        if !used_by.is_empty() {
            return Err(anyhow!(JuizError::CompositeInUseError {
                type_name: type_name.to_owned(),
                used_by,
            }));
        }
        if self.store().processes.factory(type_name).is_ok() {
            self.store_mut().processes.deregister_factory(type_name)?;
        } else {
            self.store_mut()
                .container_processes
                .deregister_factory(type_name)?;
        }
        log::info!("【削除】Composite(type_name={type_name})");
        Ok(manifest)
    }

    pub fn create_process_ref(&mut self, manifest: &ProcessManifest) -> JuizResult<ProcessPtr> {
        log::trace!("【呼出】create_process_ref(manifest={:}) called", manifest);
        let arc_pf = match self.store().processes.factory(manifest.type_name.as_str())
            .with_context(||{format!("store.container_processes.factory({}) in create_container_process_ref() in core_worker.rs", manifest.type_name.as_str())}) {
            Ok(v) => Ok(v),
            Err(e) => {
                log::error!("process_factory({}) not found", manifest.type_name);
                // ContainerProcess の型 (スロットを持つ Composite を含む) を processes: に書いた場合 (issue #169)
                if self.store().container_processes.factory(manifest.type_name.as_str()).is_ok() {
                    return Err(anyhow!(JuizError::InvalidSettingError {
                        message: format!(
                            "'{}' is a container process type. Create it in 'processes' of its container (or composite_containers), not as a process.",
                            manifest.type_name
                        ),
                    }));
                }
                Err(e)
            }
        }?;
        // 作る前に、名前・ネームスペースの検査と同じ ID の二重登録の確認をする (issue #148)
        if manifest.name.is_some() {
            let id = manifest.identifier()?;
            id.validate()?;
            self.store()
                .processes
                .check_not_registered(&id.to_string())?;
        }
        let p = arc_pf.lock()?.create_process(manifest)?;
        let p = self
            .store_mut()
            .processes
            .register(&p.identifier().to_string(), p)?
            .clone();
        // C ABI のブローカーの Process の口に知らせる (docs/spec/broker-plugin-abi.md §17.4 の出すの 1)
        crate::brokers::cabi_service::notify_created(
            &self.store().service_ports,
            &p,
            crate::brokers::cabi_service::KIND_PROCESS,
        );
        Ok(p)
    }

    pub fn destroy_process_ref(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessPtr> {
        log::trace!(
            "CoreBroker::destroy_process(identifier={}) called",
            identifier
        );
        self.store()
            .transformations
            .remove_listeners_of_process(&identifier.to_string())?;
        crate::brokers::cabi_service::notify_removed(&self.store().service_ports, &identifier.to_string());
        self.store_mut()
            .processes
            .deregister_by_id(&identifier.to_string())
    }

    pub fn create_container_ref(
        &mut self,
        type_name: &str,
        name: &str,
        mut args: CapsuleMap,
    ) -> JuizResult<ContainerPtr> {
        log::trace!("CoreBroker::create_container(manifest={:?}) called", args);
        // Anchor は System に組み込みの Container で、Factory を持たない (docs/spec/transformations.md §4.1)
        if is_anchor_type_name(type_name) {
            return self.create_anchor_ref(type_name, name, &args);
        }
        // Frame も組み込みで Factory を持たない (docs/spec/container-model.md §13.1)
        if type_name == juiz_sdk::manifests::FRAME_TYPE_NAME {
            return self.create_frame_ref(name, &args);
        }
        let arc_pf = match self.store().containers.factory(type_name)
            .with_context(||{format!("store.container_processes.factory({}) in create_container_process_ref() in core_worker.rs", type_name)}) {
            Ok(v) => Ok(v),
            Err(e) => {
                log::error!("container_factory({}) not found", type_name);
                Err(e)
            }
        }?.clone();
        let factory_wrapper_manifest = arc_pf.lock()?.profile_full()?;
        match obj_get(&factory_wrapper_manifest, "container_factory") {
            Ok(cont_manif) => match obj_get_array(cont_manif, "arguments") {
                Ok(arg_array) => {
                    for arg_value in arg_array.iter() {
                        match obj_get_str(arg_value, "name") {
                            Ok(name_str) => match obj_get(arg_value, "default") {
                                Ok(default_value) => match args.get(name_str) {
                                    Ok(_) => {}
                                    Err(_) => {
                                        let mut cp = CapsulePtr::new();
                                        cp.replace_with_value(default_value.clone());
                                        args.insert(name_str.to_owned(), cp);
                                    }
                                },
                                Err(_) => {}
                            },
                            Err(_) => {}
                        }
                    }
                }
                Err(_) => {}
            },
            Err(_) => {}
        }
        // 作る前に、名前・ネームスペースの検査と同じ ID の二重登録の確認をする (issue #148)
        let id = container_identifier_from_args(type_name, name, &args)?;
        id.validate()?;
        self.store()
            .containers
            .check_not_registered(&id.to_string())?;
        // 型の既定のモデル (docs/spec/container-model.md §5.6)。引数に `model` があれば (conf の
        // インスタンスの `model:`、`model: null` も) 使わない。conf の `model:` は呼び出し側が付け直す
        let default_model = if args.get("model").is_ok() {
            None
        } else {
            self.store()
                .models
                .default_for(type_name)
                .with_context(|| format!("the default model of Container type '{type_name}'"))?
        };
        let p = arc_pf
            .lock()?
            .create_container(self, name.to_owned(), args)?;
        let id = p.identifier().clone();
        let p = self
            .store_mut()
            .containers
            .register(&id.to_string(), p)?
            .clone();
        if let Some(model) = default_model {
            log::info!(
                "【モデル】Container({id}) has the default model of type '{type_name}' {}",
                model.info()
            );
            self.store().models.insert(&id.to_string(), model)?;
        }
        self.store().transformations.add_container(&p, None)?;
        Ok(p)
    }

    /// Frame (座標系だけの組み込みの Container、type_name `frame`) を作って登録する
    /// (docs/spec/container-model.md §13.1)。ContainerProcess は付けられない
    fn create_frame_ref(&mut self, name: &str, args: &CapsuleMap) -> JuizResult<ContainerPtr> {
        let type_name = juiz_sdk::manifests::FRAME_TYPE_NAME;
        let id = container_identifier_from_args(type_name, name, args)?;
        id.validate()?;
        self.store()
            .containers
            .check_not_registered(&id.to_string())?;
        if let Ok(processes) = args.get("processes") {
            let has_processes = processes
                .lock_as_value(|v| v.as_array().is_some_and(|a| !a.is_empty()))
                .unwrap_or(false);
            if has_processes {
                return Err(anyhow!(JuizError::ContainerManifestInvalidError {
                    message: format!("Frame ({type_name}) can not have processes."),
                }));
            }
        }
        let c = crate::transformations::frame_container_new(&id.name, &id.namespace)?;
        log::info!("【作成】Frame({})", id);
        let c = self
            .store_mut()
            .containers
            .register(&id.to_string(), c)?
            .clone();
        if let Err(e) = self.store().transformations.add_container(&c, None) {
            let _ = self.store_mut().containers.deregister_by_id(&id.to_string());
            return Err(e);
        }
        Ok(c)
    }

    /// Anchor (`periodic_anchor` / `static_anchor`) を作って登録する (docs/spec/transformations.md §4)
    fn create_anchor_ref(
        &mut self,
        type_name: &str,
        name: &str,
        args: &CapsuleMap,
    ) -> JuizResult<ContainerPtr> {
        let id = container_identifier_from_args(type_name, name, args)?;
        id.validate()?;
        self.store()
            .containers
            .check_not_registered(&id.to_string())?;
        let mut manifest = ContainerManifest::new(type_name)
            .name(id.name.as_str())
            .namespace(id.namespace.as_str());
        if let Ok(rate) = args.get("rate") {
            manifest.rate = Some(rate.lock_as_value(|v| {
                v.as_f64().ok_or_else(|| {
                    anyhow!(JuizError::ContainerManifestInvalidError {
                        message: format!("rate of {type_name} must be a number, but {v}"),
                    })
                })
            })??);
        }
        if let Ok(processes) = args.get("processes") {
            let has_processes = processes
                .lock_as_value(|v| v.as_array().is_some_and(|a| !a.is_empty()))
                .unwrap_or(false);
            if has_processes {
                return Err(anyhow!(JuizError::ContainerManifestInvalidError {
                    message: format!("Anchor ({type_name}) can not have processes."),
                }));
            }
        }
        let anchor = AnchorManifest::from_container_manifest(&manifest)?
            .expect("type_name is an anchor type");
        let c = crate::transformations::anchor_container_new(&id.name, &id.namespace, anchor)?;
        log::info!("【作成】Anchor({})", id);
        let c = self
            .store_mut()
            .containers
            .register(&id.to_string(), c)?
            .clone();
        if let Err(e) = self.store().transformations.add_container(&c, Some(anchor)) {
            let _ = self.store_mut().containers.deregister_by_id(&id.to_string());
            return Err(e);
        }
        Ok(c)
    }

    pub fn destroy_container_ref(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerProfile> {
        log::trace!(
            "CoreBroker::destroy_container_ref(identifier={}) called",
            identifier
        );
        let cont = self
            .store()
            .containers
            .get(&identifier.to_string())?
            .clone();
        // CompositeContainer のスロットが参照している Container は消せない (issue #168、仕様 §7.4)
        let referenced_by = self.composite_containers_referring_to(&cont.identifier())?;
        if !referenced_by.is_empty() {
            return Err(anyhow!(JuizError::ContainerInUseError {
                id: cont.identifier().into(),
                referenced_by,
            }));
        }
        let ids = cont
            .lock_mut()?
            .processes()
            .iter()
            .map(|cp| cp.identifier())
            .collect::<Vec<ProcessIdentifier>>();
        for pid in ids.iter() {
            self.destroy_container_process_ref(pid)?;
            //container_lock_mut(&mut cont.clone())?.purge_process(pid)?;
        }
        // Transform・Pose 通知を外し、Anchor ならスレッドを止める (docs/spec/transformations.md §10)
        self.store()
            .transformations
            .remove_container(&identifier.to_string())?;
        // 3D モデルも外す (docs/spec/container-model.md)
        self.store().models.remove(&cont.identifier().to_string())?;
        self.store_mut()
            .containers
            .deregister_by_id(&identifier.to_string())?;
        // CompositeContainer と Anchor は Factory を持たない。CompositeContainer は消すとスロットの参照を放す (参照先は消さない)
        if cont.identifier().type_name == COMPOSITE_CONTAINER_TYPE_NAME
            || juiz_sdk::manifests::is_builtin_container_type_name(&cont.identifier().type_name)
        {
            let profile = cont.lock()?.profile()?;
            log::trace!("container_destroy({}) exit", identifier);
            return Ok(profile);
        }
        let f = self
            .store()
            .containers
            .factory(cont.identifier().type_name.as_str())?;
        log::trace!("container_destroy({}) exit", identifier);
        f.lock_mut()?.destroy_container(cont)
    }

    pub fn create_container_process_ref(
        &mut self,
        container: ContainerPtr,
        manifest: &ProcessManifest,
    ) -> JuizResult<ProcessPtr> {
        log::trace!(
            "CoreBroker::create_container_process_ref(manifest={:?}) called",
            manifest
        );
        //let typ_name = type_name(&manifest)?;
        let arc_pf = match self.store().container_processes.factory(manifest.type_name.as_str())
            .with_context(||{format!("store.container_processes.factory({}) in create_container_process_ref() in core_worker.rs", manifest.type_name.as_str())}) {
            Ok(v) => Ok(v),
            Err(e) => {
                log::error!("container_process_factory({}) not found", manifest.type_name);
                log::debug!("registered container_process_factories are {:?}", self.store().container_processes.factories());
                Err(e)
            }
        }?;
        // マニフェストに結びつけ先の Container が書かれていないとき (CLI の --container_process 起動など) は、
        // 渡された Container から補う。補わないと ContainerProcess の ID が Process の形になり、
        // ID で呼び出せなくなる (issue #46)
        let cid = container.identifier();
        // ContainerProcess は所属 Container と同じネームスペースに置く (issue #148)
        if !manifest.namespace.is_empty() && manifest.namespace != cid.namespace {
            return Err(anyhow!(JuizError::InvalidNameError {
                message: format!(
                    "ContainerProcess '{}' must be in the same namespace as its Container '{}' ('{}'), but '{}'",
                    manifest.name.clone().unwrap_or_default(),
                    cid.name,
                    cid.namespace,
                    manifest.namespace
                )
            }));
        }
        let manifest = &manifest
            .clone()
            .namespace(cid.namespace.as_str())
            .container_name(manifest.container_name.clone().or(Some(cid.name)))
            .container_type(manifest.container_type.clone().or(Some(cid.type_name)));
        if manifest.name.is_some() {
            let id = manifest.identifier()?;
            id.validate()?;
            self.store()
                .container_processes
                .check_not_registered(&id.to_string())?;
        }
        let p = arc_pf
            .lock()?
            .create_container_process(container.clone(), manifest)?;
        container.lock_mut()?.register_process(p.clone())?;
        let id = p.identifier().clone();
        log::debug!("id: {:?}, {:?}", id, id.to_string());
        let p = self
            .store_mut()
            .container_processes
            .register(&id.to_string(), p)?
            .clone();
        crate::brokers::cabi_service::notify_created(
            &self.store().service_ports,
            &p,
            crate::brokers::cabi_service::KIND_CONTAINER_PROCESS,
        );
        Ok(p)
    }

    pub fn destroy_container_process_ref(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessProfile> {
        log::trace!(
            "CoreBroker::destroy_container_process_ref(identifier={}) called",
            identifier
        );
        self.store()
            .transformations
            .remove_listeners_of_process(&identifier.to_string())?;
        crate::brokers::cabi_service::notify_removed(&self.store().service_ports, &identifier.to_string());
        let process = self
            .store_mut()
            .container_processes
            .deregister_by_id(&identifier.to_string())?;
        // ContainerProcess は ProcessImpl として作られるので、所属する Container は
        // そのプロセスを登録している Container をストアから探して求める (issue #17)
        let id_str = identifier.to_string();
        let container = self
            .store()
            .containers
            .objects()
            .values()
            .find(|c| {
                c.lock()
                    .map(|c| c.process(&id_str).is_some())
                    .unwrap_or(false)
            })
            .cloned();
        if let Some(c) = container {
            c.lock_mut()?.purge_process(&id_str)?;
        }
        // 識別子の type_name は "<type_name>:<container_name>" の形なので、
        // ファクトリの検索にはプロファイルの type_name を使う
        let type_name = process.lock()?.profile()?.into_manifest().type_name;
        process.lock_mut()?.purge()?;
        let f = self
            .store()
            .container_processes
            .factory(type_name.as_str())?;
        let v = f.lock_mut()?.destroy_container_process(process);
        log::trace!("destroy_container_process_ref({}) exit", identifier);
        v
    }

    pub fn container_from_identifier(
        &mut self,
        id: &ContainerIdentifier,
    ) -> JuizResult<ContainerPtr> {
        if id.broker_type_name == "core" {
            return Ok(self.store().containers.get(&id.to_string())?.clone());
        }
        self.container_proxy_from_identifier(id)
    }

    pub fn container_from_typename_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ContainerPtr> {
        Ok(self
            .store()
            .containers
            .get(&construct_id("Container", type_name, name, "core", "core"))?
            .clone())
    }

    // pub fn container_from_manifest(&mut self, manifest: &Value) -> JuizResult<ContainerPtr> {
    //     self.container_from_identifier(&id_from_manifest_and_class_name(manifest, "Container")?)
    // }

    pub fn container_process_from_id(&self, id: &ProcessIdentifier) -> JuizResult<ProcessPtr> {
        Ok(self
            .store()
            .container_processes
            .get(&id.to_string())?
            .clone())
    }

    pub fn container_process_from_typename_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        Ok(self
            .store()
            .container_processes
            .get(&construct_id(
                "ContainerProcess",
                type_name,
                name,
                "core",
                "core",
            ))?
            .clone())
    }

    pub fn container_proxy_from_identifier(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerPtr> {
        log::info!("CoreBroker::container_proxy_from_identifier({identifier}) called");
        //let id_struct = IdentifierStruct::try_from(identifier.clone())?;
        if identifier.broker_name == "core" && identifier.broker_type_name == "core" {
            return self.container_from_identifier(identifier);
        }
        if let Some((t, n)) =
            self.resolve_id_broker(&identifier.broker_type_name, &identifier.broker_name)?
        {
            let mut id = identifier.clone();
            id.broker_type_name = t;
            id.broker_name = n;
            return self.container_proxy_from_identifier(&id);
        }
        let broker_proxy =
            self.broker_proxy(&identifier.broker_type_name, &identifier.broker_name, false)?;
        Ok(ContainerPtr::new(ContainerProxy::new(
            JuizObjectClass::Container("ContainerProxy"),
            identifier.clone(),
            broker_proxy,
        )?))
    }

    pub fn container_processes_by_container(
        &self,
        _container: ContainerPtr,
    ) -> JuizResult<Vec<ProcessPtr>> {
        for _p in self.store().container_processes.objects().into_iter() {
            //let c = (p as Arc<RwLock<ContainerProcessImpl>>).container;
        }
        todo!();
        //self.container_process_from_id(&id_from_manifest_and_class_name(manifest, "ContainerProcess")?)
    }

    // pub fn container_process_from_manifest(&self, manifest: &Value) -> JuizResult<ProcessPtr> {
    //     self.container_process_from_id(&id_from_manifest_and_class_name(manifest, "ContainerProcess")?)
    // }

    pub fn any_process_from_identifier(
        &self,
        id: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        // 手元の ID はクラス名で探す先を決める (違う一覧を探して ERROR ログを出さないため)
        if id.broker_type_name == "core" {
            return if id.class_name == "container_process" {
                self.container_process_from_id(id)
            } else {
                self.process_from_identifier(id, create_when_not_found)
            };
        }
        self.process_from_identifier(id, create_when_not_found)
            .or_else(|_| self.container_process_from_id(id))
    }

    pub fn any_process_from_typename_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        self.process_from_typename_and_name(type_name, name)
            .or_else(|_| self.container_process_from_typename_and_name(type_name, name))
    }

    // pub fn any_process_from_manifest(&self, manifest: &Value, create_when_not_found: bool) -> JuizResult<ProcessPtr> {
    //     match id_from_manifest(manifest) {
    //         Ok(id) => {
    //             return self.any_process_from_identifier(&id, create_when_not_found);
    //         },
    //         Err(_) => {
    //             let type_name = obj_get_str(manifest, "type_name")?;
    //             let name = obj_get_str(manifest, "name")?;
    //             self.any_process_from_typename_and_name(type_name, name)
    //         }
    //     }
    // }

    pub fn container_process_proxy_from_identifier(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessPtr> {
        // let id_struct = IdentifierStruct::try_from(identifier.clone())?;
        if identifier.broker_name == "core" && identifier.broker_type_name == "core" {
            return self.container_process_from_id(identifier);
        }
        if let Some((t, n)) =
            self.resolve_id_broker(&identifier.broker_type_name, &identifier.broker_name)?
        {
            let mut id = identifier.clone();
            id.broker_type_name = t;
            id.broker_name = n;
            return self.container_process_proxy_from_identifier(&id);
        }
        let broker_proxy =
            self.broker_proxy(&identifier.broker_type_name, &identifier.broker_name, false)?;
        Ok(ProcessProxy::new(
            JuizObjectClass::ContainerProcess("ProcessProxy"),
            identifier.clone(),
            broker_proxy,
        )?)
    }

    // pub fn container_process_proxy_from_manifest(&mut self, manifest: &Value) -> JuizResult<ProcessPtr> {
    //     self.container_process_proxy_from_identifier(&id_from_manifest_and_class_name(manifest, "ContainerProcess")?)
    // }

    pub fn any_process_proxy_from_identifier(
        &mut self,
        identifier_ref: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        log::trace!("CoreBroker::any_process_proxy_from_identifier({identifier_ref}) called");
        let mut identifier = identifier_ref.clone();
        identifier.class_name = "process".to_owned();
        let p = self.process_proxy_from_identifier(&identifier, create_when_not_found);
        if p.is_ok() {
            // println!("Found: {identifier:?}");
            return p;
        }
        //println!("Not Found: {identifier:?} / {p:?}");
        identifier.class_name = "container_process".to_owned();
        self.container_process_proxy_from_identifier(&identifier)
    }

    // pub fn any_process_proxy_from_manifest(&mut self, manifest: &Value, create_when_not_found: bool) -> JuizResult<ProcessPtr> {
    //     let identifier = identifier_from_manifest("core", "core", "Process", manifest)?;
    //     self.any_process_proxy_from_identifier(&identifier, create_when_not_found)
    // }

    pub fn create_ec_ref(
        &mut self,
        manifest: Value,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextFunction>>> {
        log::trace!("CoreBroker::create_ec_ref(manifest={}) called", manifest);
        let arc_pf = self
            .store()
            .ecs
            .factory(type_name(&manifest)?)
            .or_else(|e| {
                log::error!(
                    "create_ec_ref({manifest:}) failed. Searching factory failed. Error({e:})"
                );
                Err(e)
            })?;
        let p = juiz_lock(arc_pf)?
            .create(precreate_check(manifest.clone())?)
            .or_else(|e| {
                log::error!("create_ec_ref({:}) failed. Error({e})", manifest.clone());
                Err(e)
            })?;

        self.store_mut().ecs.register(p)
    }

    pub fn ec_from_id(
        &self,
        id: &Identifier,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextFunction>>> {
        self.store().ecs.get(id)
    }

    pub fn ec_proxy_from_identifier(
        &mut self,
        identifier: &Identifier,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextFunction>>> {
        log::info!("CoreBroker::ec_proxy_from_identifier({identifier}) called");
        let id_struct = IdentifierStruct::try_from(identifier.clone())?;
        if id_struct.broker_name == "core" && id_struct.broker_type_name == "core" {
            return self.ec_from_id(identifier);
        }
        if let Some((t, n)) =
            self.resolve_id_broker(&id_struct.broker_type_name, &id_struct.broker_name)?
        {
            let prefix = format!("{}://{}", id_struct.broker_type_name, id_struct.broker_name);
            let id = match identifier.strip_prefix(&prefix) {
                Some(rest) => format!("{t}://{n}{rest}"),
                None => identifier.clone(),
            };
            return self.ec_proxy_from_identifier(&id);
        }
        let broker_proxy =
            self.broker_proxy(&id_struct.broker_type_name, &id_struct.broker_name, false)?;
        Ok(ExecutionContextProxy::new(
            JuizObjectClass::ExecutionContext("ExecutionContextProxy"),
            identifier,
            broker_proxy,
        )?)
    }

    pub fn cleanup_ecs(&mut self) -> JuizResult<()> {
        for ec in self.store_mut().ecs.objects().values() {
            juiz_lock(&ec)?.stop()?;
        }
        self.store_mut().ecs.cleanup_objects()
    }

    pub fn create_topic(&mut self, topic_name_str: String) -> JuizResult<TopicPtr> {
        return Ok(if self.store().topics.contains_key(&topic_name_str) {
            // Topicがすでにある時
            self.store().topics.get(&topic_name_str).unwrap().clone()
        } else {
            // Topicがない時
            self.do_create_topic(topic_name_str)?
        });
    }

    /// conf の topics: の設定を覚え、もうある Topic にも当てる (docs/spec/large-data.md §6.1)
    pub fn set_topic_settings(
        &mut self,
        settings: HashMap<String, crate::topics::SharedMemoryConfig>,
    ) -> JuizResult<()> {
        for (name, topic) in self.store().topics.iter() {
            if let Some(c) = settings.get(name) {
                topic.set_shared_memory(Some(c.clone()))?;
            }
        }
        self.store_mut().topic_settings = settings;
        Ok(())
    }

    fn do_create_topic(&mut self, topic_name: String) -> JuizResult<TopicPtr> {
        log::trace!("do_create_topic({topic_name}) called");
        let uuid = self.system_uuid.clone();
        let topic = TopicPtr::new(topic_name.as_str(), uuid);
        topic.set_shared_memory(self.store().topic_settings.get(&topic_name).cloned())?;
        self.store_mut().topics.insert(topic_name.clone(), topic);
        Ok(self.store().topics.get(&topic_name).unwrap().clone())
    }

    /// `topic_info.name` は解決済みの完全な名前 (ProcessManifest::resolve_topic_names を参照, issue #149)
    pub fn process_publish_topic(
        &mut self,
        process: ProcessPtr,
        topic_info: TopicManifest,
    ) -> JuizResult<()> {
        log::trace!("process_publish_topic({topic_info:?}) called");
        let topic_name = topic_info.name.as_str();
        let topic = self.create_topic(topic_name.to_owned())?;
        // Topic の既存の subscribe 側と型を比べる (issue #193)
        let schema = process.lock()?.profile()?.into_manifest().output_schema;
        topic.check_publisher(schema.as_ref())?;
        let process_id = process.identifier().to_string();
        self.connect_to_topic(process, topic.clone())?;
        topic.set_publisher_type(&process_id, schema.clone())?;
        // C ABI のブローカーの Topic の口に知らせる (docs/spec/broker-plugin-abi.md §16.4 の出すの 1)
        crate::topics::external::notify_publish(&mut self.store_mut().topic_ports, &topic, schema.as_ref());
        Ok(())
    }

    /// `topic_info.name` は解決済みの完全な名前 (ProcessManifest::resolve_topic_names を参照, issue #149)
    pub fn process_subscribe_topic(
        &mut self,
        process: ProcessPtr,
        arg_name: &String,
        topic_info: TopicManifest,
    ) -> JuizResult<()> {
        log::trace!("process_subscribe_topic({arg_name}, {topic_info:?}) called");
        let topic_name = topic_info.name.as_str();
        let topic = self.create_topic(topic_name.to_owned())?;
        // Topic の既存の publish 側と型を比べる (issue #193)
        let profile = process.lock()?.profile()?;
        let schema = crate::types::argument_schema(&profile, arg_name).cloned();
        topic.check_subscriber(schema.as_ref())?;
        let process_id = process.identifier().to_string();
        //let p = self.process_from_id(&id)?.clone();
        self.connect_from_topic(process, arg_name, topic.clone())?;
        topic.set_subscriber_type(&process_id, arg_name, schema)?;
        Ok(())
    }

    fn connect_to_topic(&mut self, process: ProcessPtr, topic: TopicPtr) -> JuizResult<()> {
        log::trace!("connect_to_topic");
        // let topic_publish_connection_manifest = jvalue!({
        //     "type": "push",
        // });
        let topic_publish_connection_manifest = ConnectionManifest::new(
            ConnectionType::Push,
            process.identifier(),
            "input".to_owned(),
            topic.process_ptr().identifier(),
        );
        let _connection_profile = connection_builder::connect(
            process,
            topic.process_ptr(),
            &topic_publish_connection_manifest,
        )?;
        Ok(())
    }

    fn connect_from_topic(
        &mut self,
        process: ProcessPtr,
        arg_name: &String,
        topic: TopicPtr,
    ) -> JuizResult<()> {
        log::trace!("connect_from_topic");
        // let topic_subscribe_connection_manifest = jvalue!({
        //     "type": "push",
        // });
        // Topic の値は subscribes で指定された引数に渡す
        let topic_subscribe_connection_manifest = ConnectionManifest::new(
            ConnectionType::Push,
            topic.process_ptr().identifier(),
            arg_name.to_owned(),
            process.identifier(),
        );
        let _connection_profile = connection_builder::connect(
            topic.process_ptr(),
            process,
            &topic_subscribe_connection_manifest,
        )?;
        Ok(())
    }

    pub fn load_process_factory(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】load_process_factory({language}, {filepath})");
        let plugin = match language.as_str() {
            "rust" => JuizObjectPlugin::new_rust(PathBuf::from(filepath))?,
            "python" => JuizObjectPlugin::new_python(PathBuf::from(filepath))?,
            "cpp" => JuizObjectPlugin::new_cpp(PathBuf::from(filepath), "manifest")?,
            "haskell" => JuizObjectPlugin::new_haskell(PathBuf::from(filepath), "manifest")?,
            "zig" => JuizObjectPlugin::new_zig(PathBuf::from(filepath), "manifest")?,
            _ => {
                panic!("invalid langauge {language}")
            }
        };
        let proc_factory_ptr = register_process_factory(
            self,
            current_dir().map_or_else(|_| None, |wd| Some(wd)),
            plugin,
            "process_factory",
            None,
        )?;
        let p = proc_factory_ptr.lock()?.profile_full()?;
        Ok(p)
    }

    pub fn load_container_factory(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】load_container_factory({language}, {filepath})");
        let plugin = match language.as_str() {
            "rust" => JuizObjectPlugin::new_rust(PathBuf::from(filepath))?,
            "python" => JuizObjectPlugin::new_python(PathBuf::from(filepath))?,
            "cpp" => JuizObjectPlugin::new_cpp(PathBuf::from(filepath), "manifest")?,
            "haskell" => JuizObjectPlugin::new_haskell(PathBuf::from(filepath), "manifest")?,
            "zig" => JuizObjectPlugin::new_zig(PathBuf::from(filepath), "manifest")?,
            _ => {
                panic!("invalid langauge {language}")
            }
        };
        // let plugin = JuizObjectPlugin::new_rust(PathBuf::from(filepath))?;
        let cont_factory_ptr = register_container_factory(
            self,
            current_dir().map_or_else(|_| None, |wd| Some(wd)),
            plugin,
            "container_factory",
            None,
        )?;
        let p = cont_factory_ptr.lock()?.profile_full()?;
        Ok(p)
    }

    pub fn load_container_process_factory(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】load_container_process_factory({language}, {filepath})");
        let plugin = match language.as_str() {
            "rust" => JuizObjectPlugin::new_rust(PathBuf::from(filepath))?,
            "python" => JuizObjectPlugin::new_python(PathBuf::from(filepath))?,
            "cpp" => JuizObjectPlugin::new_cpp(PathBuf::from(filepath), "manifest")?,
            "haskell" => JuizObjectPlugin::new_haskell(PathBuf::from(filepath), "manifest")?,
            "zig" => JuizObjectPlugin::new_zig(PathBuf::from(filepath), "manifest")?,
            _ => {
                panic!("invalid langauge {language}")
            }
        };
        //let plugin = JuizObjectPlugin::new_rust(PathBuf::from(filepath))?;
        let contproc_factory_ptr = register_container_process_factory(
            self,
            current_dir().map_or_else(|_| None, |wd| Some(wd)),
            plugin,
            "container_process_factory",
            None,
        )?;
        let p = contproc_factory_ptr.lock()?.profile_full()?;
        Ok(p)
    }

    pub fn load_component(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<ComponentManifest> {
        log::trace!("【呼出】load_component({language}, {filepath})");
        let plugin = match language.as_str() {
            "rust" => JuizObjectPlugin::new_rust(PathBuf::from(filepath))?,
            "python" => JuizObjectPlugin::new_python(PathBuf::from(filepath))?,
            "cpp" => JuizObjectPlugin::new_cpp(PathBuf::from(filepath), "component_manifest")?,
            "haskell" => {
                JuizObjectPlugin::new_haskell(PathBuf::from(filepath), "component_manifest")?
            }
            "zig" => JuizObjectPlugin::new_zig(PathBuf::from(filepath), "component_manifest")?,
            _ => {
                panic!("invalid langauge {language}")
            }
        };
        register_component(
            self,
            current_dir().map_or_else(|_| None, |wd| Some(wd)),
            plugin,
        )
    }

    pub fn create_connection(
        &mut self,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("【呼出】create_connection({connection_manifest})");
        let source = self
            .any_process_proxy_from_identifier(&connection_manifest.source_process_id, true)
            .with_context(|| {
                format!(
                    "search or create source process({})",
                    &connection_manifest.source_process_id
                )
            })?;
        let destination = self
            .any_process_proxy_from_identifier(&connection_manifest.destination_process_id, true)
            .with_context(|| {
                format!(
                    "search or create destination process({})",
                    &connection_manifest.destination_process_id
                )
            })?;
        Ok(connection_builder::connect(
            source,
            destination,
            &connection_manifest,
        )?)
    }

    pub fn destroy_connection(
        &mut self,
        connection_identifier: &ConnectionIdentifier,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("【呼出】destroy_connection({connection_identifier})");
        // 入力側 (destination) と出力側 (source) のプロセスの両方からコネクションを外す
        let mut removed: Option<ConnectionProfile> = None;
        for process_id in [
            &connection_identifier.destination_identifier,
            &connection_identifier.source_identifier,
        ] {
            // 片端が別の System にあると、HTTP 越しの削除ではその端も core:// に書き換わって届く。
            // 手元に無い端は探さずに飛ばす (探すと ObjectCollection::get が ERROR を出す、issue #479)
            if process_id.broker_type_name == "core" && !self.has_local_process(process_id) {
                continue;
            }
            let Ok(process) = self.any_process_from_identifier(process_id, false) else {
                continue;
            };
            let profile = process.lock_mut()?.disconnect(connection_identifier)?;
            if let Some(profile) = profile {
                removed.get_or_insert(profile);
            }
        }
        removed.ok_or_else(|| {
            anyhow!(JuizError::ConnectionCanNotBeFoundError {
                identifier: connection_identifier.to_string()
            })
        })
    }

    /// 手元の Process / ContainerProcess の一覧にその ID があるか (ログを出さずに調べる)
    fn has_local_process(&self, id: &ProcessIdentifier) -> bool {
        let key = id.to_string();
        let store = self.store();
        store.processes.contains(&key) || store.container_processes.contains(&key)
    }

    pub fn connection_profile(
        &self,
        connection_identifier: &ConnectionIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ConnectionProfile> {
        //let source_id = &connection_identifier.source_identifier;
        //let destination_id = &connection_identifier.destination_identifier;
        // 処理 → 話題の接続では送り先が話題 (型名 topic) で、processes には無い。
        // そのときは送り元の出力側の接続から探す (issue #121)
        let dst_id = &connection_identifier.destination_identifier;
        if dst_id.type_name != "topic" {
            let dst_proc = self.any_process_from_identifier(dst_id, create_when_not_found)?;
            for con in dst_proc.lock()?.source_connections()?.into_iter() {
                if con.identifier() == *connection_identifier {
                    return Ok(con.profile());
                }
            }
        }
        let src_proc = self.any_process_from_identifier(
            &connection_identifier.source_identifier,
            create_when_not_found,
        )?;
        for con in src_proc.lock()?.destination_connections()?.into_iter() {
            if con.identifier() == *connection_identifier {
                return Ok(con.profile());
            }
        }
        Err(anyhow!(JuizError::ConnectionCanNotBeFoundError {
            identifier: connection_identifier.to_string()
        }))
    }

    pub fn connection_profile_list(&self) -> JuizResult<Vec<ConnectionProfile>> {
        log::trace!("connection_profile_list() called");
        let mut value_map: HashMap<String, ConnectionProfile> = HashMap::new();
        for (_k, p) in self.store().processes.objects().into_iter() {
            for sc in p.lock()?.source_connections()? {
                value_map.insert(sc.identifier().into(), sc.profile());
            }
            for dc in p.lock()?.destination_connections()? {
                value_map.insert(dc.identifier().into(), dc.profile());
            }
        }
        for (_k, p) in self.store().container_processes.objects().into_iter() {
            for sc in p.lock()?.source_connections()? {
                value_map.insert(sc.identifier().into(), sc.profile());
            }
            for dc in p.lock()?.destination_connections()? {
                value_map.insert(dc.identifier().into(), dc.profile());
            }
        }
        Ok(value_map
            .values()
            .map(|v| v.clone())
            .collect::<Vec<ConnectionProfile>>())
    }
}

#[test]
fn basename_test() {
    let fps = "./target/debug/increment_process.dylib";
    let fp = PathBuf::from(fps);
    assert!(fp.file_stem().unwrap() == "increment_process");
}

/// Container を作る前に、作られる Container の ID を引数から求める。
///
/// ContainerFactoryImpl::create_container と同じく、引数の `name` があればそれを、無ければ `name` を使う。
fn container_identifier_from_args(
    type_name: &str,
    name: &str,
    args: &CapsuleMap,
) -> JuizResult<ContainerIdentifier> {
    let string_arg = |key: &str| -> JuizResult<Option<String>> {
        match args.get(key) {
            Err(_) => Ok(None),
            Ok(cap) => cap.lock_as_value(|v| v.as_str().map(|s| s.to_owned())),
        }
    };
    let name = string_arg("name")?.unwrap_or_else(|| name.to_owned());
    let namespace = string_arg("namespace")?.unwrap_or_default();
    ContainerManifest::new(type_name)
        .name(name.as_str())
        .namespace(namespace.as_str())
        .identifier()
}

fn precreate_check(manifest: Value) -> JuizResult<Value> {
    log::trace!("precreate_check(manifest={manifest:}) called");
    gen_identifier(gen_name_if_noname(check_has_type_name(manifest)?)?).or_else(|e| {
        log::trace!("precreate_check() failed. Error({e})");
        Err(e)
    })
}

fn gen_name_if_noname(mut manifest: Value) -> JuizResult<Value> {
    if manifest.get("name").is_some() {
        return Ok(manifest);
    }
    let name = type_name(&manifest)?.to_string() + "0";
    manifest
        .as_object_mut()
        .unwrap()
        .insert("name".to_string(), jvalue!(name));
    return Ok(manifest);
}

fn gen_identifier(mut manifest: Value) -> JuizResult<Value> {
    let name = obj_get_str(&manifest, "name")?;
    let type_name = obj_get_str(&manifest, "type_name")?;
    let id = "core://".to_string() + name + ":" + type_name;
    manifest
        .as_object_mut()
        .unwrap()
        .insert("identifier".to_string(), jvalue!(id));
    return Ok(manifest);
}

fn check_has_type_name(manifest: Value) -> JuizResult<Value> {
    let manifest_updated = manifest.clone();
    // let _ = obj_get_str(&manifest,"name")?;
    let _ = obj_get_str(&manifest, "type_name")?;
    return Ok(manifest_updated);
}

/// Composite の式の木が `type_name` の Factory を子として使っているか (issue #171)
fn composite_node_uses(node: &juiz_sdk::manifests::CompositeNode, type_name: &str) -> bool {
    node.process == type_name
        || node.args.values().any(|arg| match arg {
            juiz_sdk::manifests::CompositeArgument::Node(child) => {
                composite_node_uses(child, type_name)
            }
            _ => false,
        })
}

/// Transformations の Pose 通知 (docs/spec/transformations.md §8.3)
impl CoreWorker {
    /// Pose 通知を登録する。Process は ID か名前 (`namespace` から解決)。
    /// 引数 `arg` は Process の引数が 1 つなら省略でき、型は `juiz_std.geometry.PoseStamped` か any でなければエラー
    pub fn create_pose_listener(
        &mut self,
        manifest: PoseListenerManifest,
        namespace: &str,
    ) -> JuizResult<Value> {
        let listener_error = |message: String| anyhow!(JuizError::PoseListenerError { message });
        let manifest = manifest.validated()?;
        let process = self
            .resolve_listener_process(&manifest.process, namespace)
            .with_context(|| format!("resolving process of pose listener ({manifest:?})"))?;
        let profile = process.lock()?.profile()?;
        let arg = match &manifest.arg {
            Some(a) => {
                if !profile.arguments.iter().any(|p| &p.name == a) {
                    return Err(listener_error(format!(
                        "Process ({}) does not have argument '{a}'.",
                        process.identifier()
                    )));
                }
                a.clone()
            }
            None => match profile.arguments.as_slice() {
                [only] => only.name.clone(),
                _ => {
                    return Err(listener_error(format!(
                        "'arg' is required because Process ({}) has {} arguments.",
                        process.identifier(),
                        profile.arguments.len()
                    )))
                }
            },
        };
        if let Some(schema) = crate::types::argument_schema(&profile, &arg) {
            if schema.name != POSE_STAMPED_TYPE_NAME && schema.name != juiz_sdk::types::ANY_FULL_NAME {
                return Err(listener_error(format!(
                    "argument '{arg}' of Process ({}) must be {POSE_STAMPED_TYPE_NAME}, but {}.",
                    process.identifier(),
                    schema.name
                )));
            }
        }
        self.store().transformations.add_listener(
            &manifest.container,
            process,
            &arg,
            manifest.reference.as_deref(),
            manifest.on_update,
            manifest.initial,
            namespace,
        )
    }

    /// Pose 通知で呼ぶ Process を探す。ID (別 System の Process も可) か、Process・ContainerProcess の名前
    fn resolve_listener_process(&mut self, reference: &str, namespace: &str) -> JuizResult<ProcessPtr> {
        if reference.contains("://") {
            let id = ProcessIdentifier::try_from(reference)?;
            return if id.broker_type_name == "core" {
                self.any_process_from_identifier(&id, false)
            } else {
                self.any_process_proxy_from_identifier(&id, true)
            };
        }
        let (path, type_name) = match reference.split_once("::") {
            Some((p, t)) => (p, Some(t)),
            None => (reference, None),
        };
        let full = juiz_sdk::topic_identifier::resolve_topic_name(namespace, path)?;
        let (ns, name) = juiz_sdk::identifier::split_namespace(&full);
        let store = self.store();
        let found = store
            .processes
            .objects()
            .values()
            .chain(store.container_processes.objects().values())
            .filter(|p| {
                let id = p.identifier();
                id.namespace == ns
                    && id.name == name
                    && type_name.map_or(true, |t| id.type_name == t)
            })
            .cloned()
            .collect::<Vec<ProcessPtr>>();
        match found.len() {
            0 => Err(anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: reference.to_owned()
            })),
            1 => Ok(found.into_iter().next().unwrap()),
            _ => Err(anyhow!(JuizError::InvalidValueError {
                message: format!(
                    "Process name '{reference}' is ambiguous. Use the identifier instead."
                ),
            })),
        }
    }
}

/// Pose 通知で渡す値の型 (docs/spec/transformations.md §8.3)
const POSE_STAMPED_TYPE_NAME: &str = "juiz_std.geometry.PoseStamped";
