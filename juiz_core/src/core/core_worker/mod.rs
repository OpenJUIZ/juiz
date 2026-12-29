//! CoreWorker: System の中身を、機能ごとの登録所 (issue #749、[`super::registries`]) を束ねて扱う。
//!
//! 登録所をまたぐ仕事 (Container を消すときに ContainerProcess・Transformations・3D モデルを片付けるなど) と、
//! ほかの System にあるものへの Proxy ([`proxies`])・プラグインの読み込み ([`plugins`])・
//! Pose 通知 ([`pose_listener`]) をここで受け持つ。公開メソッドの名前は Step 8 (#751) で CONTRIBUTING の規則にそろえた。

mod plugins;
mod pose_listener;
mod proxies;

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

use juiz_sdk::{
    anyhow::anyhow,
    identifier::ConnectionIdentifier,
    connections::{ConnectionManifest, ConnectionProfile},
    manifests::{
        is_anchor_type_name, CompositeManifest, ContainerIdentifier, ContainerProfile,
        ProcessProfile,
    },
    identifier::ProcessIdentifier,
};
use uuid::Uuid;

use crate::brokers::crud::localize_identifier::is_same_broker;
use super::{composites, connections, core_store::CoreStore};
use crate::{
    connections::connection_builder::connection_builder,
    ecs::execution_context_control::ExecutionContextControl, prelude::*, topics::TopicPtr,
};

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
        let store = CoreStore::new(uuid, manifest);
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

    pub fn option_mut(&mut self) -> &mut Value {
        self.store_mut().option_mut()
    }

    /// 使用中のポートにいた juiz を mastersystem として予約する。conf に mastersystem があれば予約せず false を返す
    pub fn reserve_master_broker(&mut self, master_info: Value) -> JuizResult<bool> {
        log::trace!("reserve_master_broker({master_info:}) called");
        let manif = get_hashmap_mut(self.store_mut().manifest_mut())?;
        if manif.contains_key("mastersystem") {
            log::info!(
                "manifest already contains master system information. Reservation is skipped."
            );
            return Ok(false);
        }
        log::debug!("Master system ({master_info:}) is reserved.");
        manif.insert("mastersystem".to_owned(), master_info);
        Ok(true)
    }
}

/// Process・ContainerProcess
impl CoreWorker {
    pub fn process(
        &self,
        identifier: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        if identifier.broker_type_name == "core" {
            return self.store.processes.get_by_id(identifier);
        }
        self.process_proxy(identifier, create_when_not_found)
    }

    pub fn process_by_type_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        self.store.processes.get_by_type_and_name(type_name, name)
    }

    pub fn create_process(&mut self, manifest: &ProcessManifest) -> JuizResult<ProcessPtr> {
        log::trace!("【呼出】create_process(manifest={:}) called", manifest);
        // ContainerProcess の型 (スロットを持つ Composite を含む) を processes: に書いた場合 (issue #169)
        let type_name = manifest.type_name.as_str();
        if !self.store.processes.has_factory(type_name)
            && self.store.container_processes.has_factory(type_name)
        {
            return Err(anyhow!(JuizError::InvalidSettingError {
                message: format!(
                    "'{type_name}' is a container process type. Create it in 'processes' of its container (or composite_containers), not as a process."
                ),
            }));
        }
        let p = self.store.processes.create(manifest)?;
        // C ABI のブローカーの Process の口に知らせる (docs/spec/broker-plugin-abi.md §17.4 の出すの 1)
        crate::brokers::cabi_service::notify_created(
            &self.store.service_ports,
            &p,
            crate::brokers::cabi_service::KIND_PROCESS,
        );
        Ok(p)
    }

    pub fn destroy_process(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessPtr> {
        log::trace!("CoreWorker::destroy_process(identifier={identifier}) called");
        self.store
            .transformations
            .remove_listeners_of_process(&identifier.to_string())?;
        crate::brokers::cabi_service::notify_removed(
            &self.store.service_ports,
            &identifier.to_string(),
        );
        self.store.processes.destroy(identifier)
    }

    pub fn create_container_process(
        &mut self,
        container: ContainerPtr,
        manifest: &ProcessManifest,
    ) -> JuizResult<ProcessPtr> {
        log::trace!("CoreWorker::create_container_process(manifest={manifest:?}) called");
        let p = self.store.container_processes.create(container, manifest)?;
        crate::brokers::cabi_service::notify_created(
            &self.store.service_ports,
            &p,
            crate::brokers::cabi_service::KIND_CONTAINER_PROCESS,
        );
        Ok(p)
    }

    pub fn destroy_container_process(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessProfile> {
        log::trace!("CoreWorker::destroy_container_process(identifier={identifier}) called");
        self.store
            .transformations
            .remove_listeners_of_process(&identifier.to_string())?;
        crate::brokers::cabi_service::notify_removed(
            &self.store.service_ports,
            &identifier.to_string(),
        );
        let store = &mut self.store;
        store
            .container_processes
            .destroy(identifier, &store.containers)
    }

    pub fn container_process(&self, id: &ProcessIdentifier) -> JuizResult<ProcessPtr> {
        self.store.container_processes.get_by_id(id)
    }

    pub fn container_process_by_type_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        self.store
            .container_processes
            .get_by_type_and_name(type_name, name)
    }

    pub fn container_processes_by_container(
        &self,
        _container: ContainerPtr,
    ) -> JuizResult<Vec<ProcessPtr>> {
        // 使われていない。panic させずにエラーを返す (issue #745)
        Err(anyhow!(
            "CoreWorker::container_processes_by_container is not implemented"
        ))
    }

    pub fn any_process(
        &self,
        id: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        // 手元の ID はクラス名で探す先を決める (違う一覧を探して ERROR ログを出さないため)
        if id.broker_type_name == "core" {
            return if id.class_name == "container_process" {
                self.container_process(id)
            } else {
                self.process(id, create_when_not_found)
            };
        }
        self.process(id, create_when_not_found)
            .or_else(|_| self.container_process(id))
    }

    pub fn any_process_by_type_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        self.process_by_type_and_name(type_name, name)
            .or_else(|_| self.container_process_by_type_and_name(type_name, name))
    }

    /// 手元の Process / ContainerProcess の一覧にその ID があるか (ログを出さずに調べる)
    fn has_local_process(&self, id: &ProcessIdentifier) -> bool {
        let key = id.to_string();
        self.store.processes.contains(&key) || self.store.container_processes.contains(&key)
    }
}

/// Container
impl CoreWorker {
    pub fn create_container(
        &mut self,
        type_name: &str,
        name: &str,
        args: CapsuleMap,
    ) -> JuizResult<ContainerPtr> {
        log::trace!(
            "CoreWorker::create_container(manifest={:?}) called",
            args
        );
        // Anchor は System に組み込みの Container で、Factory を持たない (docs/spec/transformations.md §4.1)
        if is_anchor_type_name(type_name) {
            let (c, anchor) = self
                .store
                .containers
                .create_anchor(type_name, name, &args)?;
            return self.add_builtin_to_transformations(c, Some(anchor));
        }
        // Frame も組み込みで Factory を持たない (docs/spec/container-model.md §13.1)
        if type_name == juiz_sdk::manifests::FRAME_TYPE_NAME {
            let c = self.store.containers.create_frame(name, &args)?;
            return self.add_builtin_to_transformations(c, None);
        }
        let (factory, args) = self
            .store
            .containers
            .prepare_create(type_name, name, args)?;
        // 型の既定のモデル (docs/spec/container-model.md §5.6)。引数に `model` があれば (conf の
        // インスタンスの `model:`、`model: null` も) 使わない。conf の `model:` は呼び出し側が付け直す
        let default_model = if args.get("model").is_ok() {
            None
        } else {
            self.store.models.default_for(type_name).map_err(|e| {
                e.context(format!("the default model of Container type '{type_name}'"))
            })?
        };
        // Factory は CoreWorker を受け取る (プラグインの Container がブローカーを使うため)
        let c = factory
            .lock()?
            .create_container(self, name.to_owned(), args)?;
        let id = c.identifier().to_string();
        let c = self.store.containers.register(&id, c)?.clone();
        if let Some(model) = default_model {
            log::info!(
                "【モデル】Container({id}) has the default model of type '{type_name}' {}",
                model.info()
            );
            self.store.models.insert(&id, model)?;
        }
        self.store.transformations.add_container(&c, None)?;
        Ok(c)
    }

    /// 組み込みの Container (Anchor・Frame) を Transformations に足す。足せなければ登録も戻す
    fn add_builtin_to_transformations(
        &mut self,
        c: ContainerPtr,
        anchor: Option<juiz_sdk::manifests::AnchorManifest>,
    ) -> JuizResult<ContainerPtr> {
        if let Err(e) = self.store.transformations.add_container(&c, anchor) {
            let _ = self
                .store
                .containers
                .deregister_by_id(&c.identifier().to_string());
            return Err(e);
        }
        Ok(c)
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
        let c = self
            .store
            .containers
            .create_composite(name, namespace, slots)?;
        self.store.transformations.add_container(&c, None)?;
        Ok(c)
    }

    pub fn destroy_container(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerProfile> {
        log::trace!("CoreWorker::destroy_container(identifier={identifier}) called");
        let cont = self.store.containers.get(&identifier.to_string())?.clone();
        // CompositeContainer のスロットが参照している Container は消せない (issue #168、仕様 §7.4)
        let referenced_by = self
            .store
            .containers
            .composites_referring_to(&cont.identifier())?;
        if !referenced_by.is_empty() {
            return Err(anyhow!(JuizError::ContainerInUseError {
                id: cont.identifier().into(),
                referenced_by,
            }));
        }
        let ids = cont
            .processes()
            .iter()
            .map(|cp| cp.identifier())
            .collect::<Vec<ProcessIdentifier>>();
        for pid in ids.iter() {
            self.destroy_container_process(pid)?;
        }
        // Transform・Pose 通知を外し、Anchor ならスレッドを止める (docs/spec/transformations.md §10)
        self.store
            .transformations
            .remove_container(&identifier.to_string())?;
        // 3D モデルも外す (docs/spec/container-model.md)
        self.store.models.remove(&cont.identifier().to_string())?;
        let profile = self.store.containers.destroy(cont);
        log::trace!("container_destroy({}) exit", identifier);
        profile
    }

    pub fn container(
        &mut self,
        id: &ContainerIdentifier,
    ) -> JuizResult<ContainerPtr> {
        if id.broker_type_name == "core" {
            return Ok(self.store.containers.get(&id.to_string())?.clone());
        }
        self.container_proxy(id)
    }

    pub fn container_by_type_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ContainerPtr> {
        self.store.containers.get_by_type_and_name(type_name, name)
    }
}

/// Composite
impl CoreWorker {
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
        let s = &mut self.store;
        composites::register(&mut s.processes, &s.container_processes, composite)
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
        let s = &mut self.store;
        composites::register_with_slots(&s.processes, &mut s.container_processes, composite)
    }

    /// Composite の Factory を登録し、その manifest を返す (issue #171)
    ///
    /// スロット (`containers`) が無ければ [`CoreWorker::register_composite`]、あれば
    /// [`CoreWorker::register_composite_container`] で登録する。conf の `composites:` と API の composite/create で使う。
    pub fn register_composite_any(
        &mut self,
        composite: &CompositeManifest,
    ) -> JuizResult<ProcessManifest> {
        let s = &mut self.store;
        composites::register_any(&mut s.processes, &mut s.container_processes, composite)
    }

    /// 登録済みの Composite の Factory の型名 (スロットの有無を問わず、名前順。issue #171)
    pub fn composite_type_names(&self) -> JuizResult<Vec<String>> {
        Ok(
            composites::manifests(&self.store.processes, &self.store.container_processes)?
                .into_iter()
                .map(|m| m.type_name)
                .collect(),
        )
    }

    /// Composite の Factory の manifest (issue #171)。Composite でない Factory なら [`JuizError::NotCompositeError`]
    pub fn composite_manifest(&self, type_name: &str) -> JuizResult<ProcessManifest> {
        composites::manifest(
            &self.store.processes,
            &self.store.container_processes,
            type_name,
        )
    }

    /// Composite の Factory の登録を外し、その manifest を返す (issue #171)
    ///
    /// その型のインスタンス (Process / ContainerProcess) があるか、他の Composite が子として使っていれば
    /// [`JuizError::CompositeInUseError`]。先にそちらを消す。Composite でない Factory は消せない。
    pub fn deregister_composite(&mut self, type_name: &str) -> JuizResult<ProcessManifest> {
        log::trace!("【呼出】deregister_composite(type_name={type_name})");
        let s = &mut self.store;
        composites::deregister(&mut s.processes, &mut s.container_processes, type_name)
    }
}

/// 型の登録所と Factory の一覧
impl CoreWorker {
    /// 型の登録所 (issue #193)。登録済みの Factory (Process・ContainerProcess・Composite) の
    /// manifest にある引数と戻り値の型から作るので、Factory を足し外しすれば中身も変わる
    pub fn type_registry(&self) -> JuizResult<crate::types::TypeRegistry> {
        let mut registry = crate::types::TypeRegistry::new();
        for m in self.store.processes.factory_manifests()? {
            registry.add_manifest(&m);
        }
        for m in self.store.container_processes.factory_manifests()? {
            registry.add_manifest(&m);
        }
        // Transformations の API の引数・戻り値の型 (juiz_std.geometry、issue #370)
        for s in crate::transformations::api_types::transformations_type_schemas()? {
            registry.add_schema(
                &s,
                crate::transformations::api_types::TRANSFORMATIONS_TYPE_USER,
            )?;
        }
        // Container の 3D モデルのモデル情報の型 (juiz_std.model、docs/spec/container-model.md §8)
        for s in crate::models::container_model_type_schemas()? {
            registry.add_schema(&s, crate::models::CONTAINER_MODEL_TYPE_USER)?;
        }
        // ブローカーが取り込んだ Topic の型 (docs/spec/broker-plugin-abi.md §16.6)。止まったブローカーの分は載せない
        for port in self.store.topics.open_ports() {
            for (name, s) in port.imported_types() {
                if let Err(e) = registry.add_schema(&s, &format!("topic:{name}")) {
                    log::warn!(
                        "TypeRegistry: type {} of topic {name} is skipped ({e})",
                        s.name
                    );
                }
            }
        }
        Ok(registry)
    }

    /// 登録済みの Factory の種類 (`process` / `container_process`) と manifest (種類・型名の順、issue #197)
    pub fn factory_manifests(&self) -> JuizResult<Vec<crate::types::openapi::FactoryManifest>> {
        let mut out = Vec::new();
        for m in self.store.processes.factory_manifests()? {
            out.push(("process", m));
        }
        for m in self.store.container_processes.factory_manifests()? {
            out.push(("container_process", m));
        }
        out.sort_by(|(k1, m1), (k2, m2)| (k1, &m1.type_name).cmp(&(k2, &m2.type_name)));
        Ok(out)
    }
}

/// ExecutionContext
impl CoreWorker {
    pub fn create_ec(
        &mut self,
        manifest: &crate::ecs::ExecutionContextManifest,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextControl>>> {
        log::trace!("CoreWorker::create_ec(manifest={manifest:?}) called");
        self.store.ecs.create(manifest)
    }

    pub fn ec(
        &self,
        id: &Identifier,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextControl>>> {
        self.store.ecs.get(id)
    }

    pub fn cleanup_ecs(&mut self) -> JuizResult<()> {
        self.store.ecs.cleanup()
    }
}

/// Topic
impl CoreWorker {
    pub fn create_topic(&mut self, topic_name_str: String) -> JuizResult<TopicPtr> {
        self.store.topics.get_or_create(&topic_name_str)
    }

    /// conf の topics: の設定を覚え、もうある Topic にも当てる (docs/spec/large-data.md §6.1)
    pub fn set_topic_settings(
        &mut self,
        settings: HashMap<String, crate::topics::SharedMemoryConfig>,
    ) -> JuizResult<()> {
        self.store.topics.set_settings(settings)
    }

    /// `topic_info.name` は解決済みの完全な名前 (ProcessManifest::resolve_topic_names を参照, issue #149)
    pub fn process_publish_topic(
        &mut self,
        process: ProcessPtr,
        topic_info: TopicManifest,
    ) -> JuizResult<()> {
        log::trace!("process_publish_topic({topic_info:?}) called");
        self.store.topics.publish(process, topic_info.name.as_str())
    }

    /// `topic_info.name` は解決済みの完全な名前 (ProcessManifest::resolve_topic_names を参照, issue #149)
    pub fn process_subscribe_topic(
        &mut self,
        process: ProcessPtr,
        arg_name: &String,
        topic_info: TopicManifest,
    ) -> JuizResult<()> {
        log::trace!("process_subscribe_topic({arg_name}, {topic_info:?}) called");
        self.store
            .topics
            .subscribe(process, arg_name, topic_info.name.as_str())
    }
}

/// 片端だけが別の System にあるか
pub(crate) fn is_cross_system(source: &ProcessIdentifier, destination: &ProcessIdentifier) -> bool {
    (source.broker_type_name == "core") != (destination.broker_type_name == "core")
}

/// 接続
impl CoreWorker {
    pub fn create_connection(
        &mut self,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("【呼出】create_connection({connection_manifest})");
        let (source, destination, manifest) = self.prepare_connection(connection_manifest)?;
        connection_builder::connect(source, destination, &manifest)
    }

    /// 接続を作る準備。両端の Process (別の System のものは Proxy) と、つなぐときに使う manifest を返す。
    /// 相手の System には問い合わせない
    pub(crate) fn prepare_connection(
        &mut self,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<(ProcessPtr, ProcessPtr, ConnectionManifest)> {
        let manifest = self.cross_system_manifest(connection_manifest)?;
        let source = self
            .any_process_proxy(&manifest.source_process_id, true)
            .map_err(|e| {
                e.context(format!(
                    "search or create source process({})",
                    &manifest.source_process_id
                ))
            })?;
        let destination = self
            .any_process_proxy(&manifest.destination_process_id, true)
            .map_err(|e| {
                e.context(format!(
                    "search or create destination process({})",
                    &manifest.destination_process_id
                ))
            })?;
        Ok((source, destination, manifest))
    }

    /// 片端だけが別の System にある接続なら、相手がこちらの端を見つけられるように自分の UUID を付ける (issue #775)。
    ///
    /// 系をまたぐ pull はまだ動かない (docs/spec/conditional-dataflow.md §4.6)。つなぐと受け側の実行が
    /// 毎回失敗するので、エラーにする
    pub(crate) fn cross_system_manifest(
        &self,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionManifest> {
        let mut manifest = connection_manifest.clone();
        manifest.requester_system = None;
        self.localize_own_broker(&mut manifest.source_process_id);
        self.localize_own_broker(&mut manifest.destination_process_id);
        if is_cross_system(
            &manifest.source_process_id,
            &manifest.destination_process_id,
        ) {
            if manifest.connection_type == ConnectionType::Pull {
                return Err(anyhow!(JuizError::InvalidArgumentError {
                    message: format!(
                        "pull connection between Systems is not supported ({} -> {}). Use push or apply",
                        manifest.source_process_id, manifest.destination_process_id
                    )
                }));
            }
            manifest.requester_system = Some(self.system_uuid.to_string());
        }
        Ok(manifest)
    }

    /// この System 自身のブローカーを指す ID を core の ID にする。
    /// そのままだと自分への Proxy を作り、自分に要求を送って応答を待つことになる (issue #756、#775)
    pub(crate) fn localize_own_broker(&self, id: &mut ProcessIdentifier) {
        let is_own = id.broker_type_name == "local"
            || self.store.brokers_profile_full().is_ok_and(|brokers| {
                brokers.iter().any(|b| {
                    b.type_name == id.broker_type_name && is_same_broker(&id.broker_name, &b.name)
                })
            });
        if is_own {
            id.broker_type_name = "core".to_owned();
            id.broker_name = "core".to_owned();
        }
    }

    /// この System の Process が持つ接続を外す。別の System にある端は触らない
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
            if process_id.broker_type_name != "core" || !self.has_local_process(process_id) {
                continue;
            }
            let Ok(process) = self.any_process(process_id, false) else {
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

    pub fn connection_profile(
        &self,
        connection_identifier: &ConnectionIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ConnectionProfile> {
        // 処理 → 話題の接続では送り先が話題 (型名 topic) で、processes には無い。
        // そのときは送り元の出力側の接続から探す (issue #121)
        let dst_id = &connection_identifier.destination_identifier;
        if dst_id.type_name != "topic" {
            let dst = self.any_process(dst_id, create_when_not_found)?;
            if let Some(p) = connections::find_in_sources(&dst, connection_identifier)? {
                return Ok(p);
            }
        }
        let src = self.any_process(
            &connection_identifier.source_identifier,
            create_when_not_found,
        )?;
        if let Some(p) = connections::find_in_destinations(&src, connection_identifier)? {
            return Ok(p);
        }
        Err(anyhow!(JuizError::ConnectionCanNotBeFoundError {
            identifier: connection_identifier.to_string()
        }))
    }

    pub fn connection_profile_list(&self) -> JuizResult<Vec<ConnectionProfile>> {
        log::trace!("connection_profile_list() called");
        connections::profiles(
            self.store
                .processes
                .objects()
                .values()
                .chain(self.store.container_processes.objects().values()),
        )
    }
}
