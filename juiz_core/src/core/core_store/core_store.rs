use super::buffer_object_collection::BufferObjectCollection;
use std::collections::HashMap;

use crate::core::container_profile_value;
use crate::core::registries::{
    ContainerProcessRegistry, ContainerRegistry, EcRegistry, ProcessRegistry, TopicRegistry,
};
use crate::prelude::*;

use juiz_sdk::anyhow::{self};
use juiz_sdk::manifests::{ContainerIdentifier, ContainerProfile};
use juiz_sdk::process_identifier::ProcessIdentifier;
use juiz_sdk::topic_identifier::TopicIdentifier;
use uuid::Uuid;

/// System の中身。機能ごとの登録所 (issue #749) と、ブローカー・Transformations・3D モデルを持つ
pub struct CoreStore {
    manifest: Value,
    broker_factories_manifests: HashMap<Identifier, Value>,
    brokers_manifests: Vec<BrokerProfile>,
    /// Topic の登録所 (conf の topics: の設定と C ABI のブローカーの Topic の口も持つ)
    pub topics: TopicRegistry,
    /// C ABI のブローカーの Process の口 (docs/spec/broker-plugin-abi.md §17.4)
    pub(crate) service_ports: Vec<std::sync::Arc<crate::brokers::cabi_service::CabiServicePort>>,

    pub processes: ProcessRegistry,
    pub containers: ContainerRegistry,
    pub container_processes: ContainerProcessRegistry,
    pub ecs: EcRegistry,
    pub broker_proxies: Box<BufferObjectCollection<dyn BrokerProxy, dyn BrokerProxyFactory>>,
    /// Transformations 登録所 (docs/spec/transformations.md §9.1)
    pub transformations: crate::transformations::TransformationsPtr,
    /// Container の 3D モデルの登録所 (docs/spec/container-model.md §5)
    pub models: crate::models::ContainerModelsPtr,
}

/// setup の途中で失敗したときなど、cleanup を通らずに捨てられる場合も、
/// オブジェクトをファクトリ (プラグインのライブラリ) より先に、ContainerProcess を Container より先に捨てる。
/// フィールドの宣言順に捨てると、ライブラリを閉じた後に Container を捨てて落ちる。
impl Drop for CoreStore {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

impl CoreStore {
    pub fn new(system_uuid: Uuid, manifest: Value) -> CoreStore {
        let transformations = crate::transformations::Transformations::new();
        let models = crate::models::ContainerModels::new();
        // ContainerProcess からの 3D モデルの差し替えは Transformations の口を通る (container-model.md §13.2)
        let _ = transformations.set_models(&models);
        CoreStore {
            manifest,
            brokers_manifests: Vec::new(),
            broker_proxies: BufferObjectCollection::new("broker_proxy"),
            broker_factories_manifests: HashMap::new(),
            topics: TopicRegistry::new(system_uuid),
            service_ports: Vec::new(),
            processes: ProcessRegistry::new(),
            containers: ContainerRegistry::new(),
            container_processes: ContainerProcessRegistry::new(),
            ecs: EcRegistry::new(),
            transformations,
            models,
        }
    }

    pub fn manifest(&self) -> Value {
        self.manifest.clone()
    }

    pub fn manifest_ref(&self) -> &Value {
        &self.manifest
    }

    pub fn manifest_mut(&mut self) -> &mut Value {
        &mut self.manifest
    }

    pub fn get_opt_mut(&mut self) -> &mut Value {
        let manif_obj = self.manifest.as_object_mut().unwrap();
        if manif_obj.contains_key("option") {
            manif_obj.get_mut("option").unwrap()
        } else {
            manif_obj.insert("option".to_owned(), jvalue!({}));
            manif_obj.get_mut("option").unwrap()
        }
    }

    pub fn clear(&mut self) -> JuizResult<()> {
        log::trace!("CoreStore::clear() called");
        // Periodic Anchor のスレッドを止め、Container を登録所から外してから捨てる
        self.transformations.clear()?;
        self.models.clear()?;
        self.clear_container_process_factories()?;
        self.clear_container_factories()?;
        self.clear_process_factories()?;
        self.clear_broker_factories()?;
        Ok(())
    }

    fn clear_container_process_factories(&mut self) -> JuizResult<()> {
        log::trace!("clear_container_process_factories() called");
        self.container_processes.clear()?;
        Ok(())
    }

    fn clear_container_factories(&mut self) -> JuizResult<()> {
        log::trace!("clear_container_factories() called");
        self.containers.clear()?;
        Ok(())
    }

    fn clear_process_factories(&mut self) -> JuizResult<()> {
        log::trace!("clear_broker_factories() called");
        self.processes.clear()?;
        Ok(())
    }

    fn clear_broker_factories(&mut self) -> JuizResult<()> {
        log::trace!("clear_broker_factories() called");
        self.broker_factories_manifests.clear();
        self.brokers_manifests.clear();
        self.broker_proxies.clear()?;
        Ok(())
    }

    pub fn register_broker_manifest(&mut self, b: BrokerProfile) -> JuizResult<()> {
        self.brokers_manifests.push(b);
        Ok(())
    }

    pub fn register_broker_factory_manifest(
        &mut self,
        type_name: &str,
        b: Value,
    ) -> JuizResult<()> {
        log::trace!("core_store::register_broker_factory_manifest(type_name={type_name:?}) called");
        self.broker_factories_manifests
            .insert(type_name.to_string(), b);
        Ok(())
    }

    fn broker_factories_profile_full(&self) -> JuizResult<Value> {
        Ok(jvalue!(self.broker_factories_manifests))
    }

    pub fn broker_profile(&self, id: &Identifier) -> JuizResult<BrokerProfile> {
        for b in &self.brokers_manifests {
            let bi: Identifier = b.clone().into();
            if bi == *id {
                return Ok(b.clone());
            }
        }
        Err(anyhow::Error::from(JuizError::BrokerProfileNotFoundError {
            id: id.to_string(),
        }))
    }

    pub fn brokers_profile_full(&self) -> JuizResult<Vec<BrokerProfile>> {
        Ok(self
            .brokers_manifests
            .iter()
            .map(|v| v.clone().into())
            .collect())
    }

    pub fn brokers_list_ids(&self) -> JuizResult<Vec<String>> {
        log::trace!("CoreStore::brokers_list_ids() called");
        self.brokers_manifests
            .iter()
            .map(|pv| Ok(pv.clone().into()))
            .collect()
    }

    pub fn topics_list_ids(&self) -> JuizResult<Vec<TopicIdentifier>> {
        self.topics.ids()
    }

    pub fn topics_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.topics.profiles_full()
    }

    pub fn processes_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.processes.profiles_full()
    }

    pub fn container_processes_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.container_processes.profiles_full()
    }

    pub fn containers_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.containers
            .objects()
            .iter()
            .map(|(_k, c)| {
                let mut profile = self.container_profile(c)?;
                // 3D モデルのモデル情報 (container-model.md §7)。管理画面の 3D 表示 (§12) が使う
                profile.model = self.models.info_for_listing(&c.identifier().to_string());
                container_profile_value(&profile)
            })
            .collect()
    }

    /// Container の profile。processes には、この Container に属する ContainerProcess の profile を入れる。
    /// Container 自身の profile の processes は空のままなので、登録所から集める (issue #112)
    pub fn container_profile(&self, container: &ContainerPtr) -> JuizResult<ContainerProfile> {
        // ContainerProcess の profile は Container を参照するので、Container のロックは先に外す
        let mut profile = { container.lock()?.profile()? };
        profile.processes = self.container_processes.profiles_of_container(&profile)?;
        Ok(profile)
    }

    pub fn processes_id(&self) -> Vec<ProcessIdentifier> {
        self.processes.ids()
    }

    pub fn containers_id(&self) -> Vec<ContainerIdentifier> {
        self.containers.ids()
    }

    pub fn container_processes_id(&self) -> Vec<ProcessIdentifier> {
        self.container_processes.ids()
    }

    pub fn profile_full(&self) -> JuizResult<Value> {
        let r = self.broker_proxies.list_ids()?;
        Ok(jvalue!({
            "process_factories": self.processes.factories_profile_full()?,
            "container_factories": self.containers.factories_profile_full()?,
            "container_process_factories": self.container_processes.factories_profile_full()?,
            "processes": self.processes_profile_full()?,
            "containers": self.containers_profile_full()?,
            "container_processes": self.container_processes_profile_full()?,
            "brokers": self.brokers_profile_full()?,
            "broker_factories": self.broker_factories_profile_full()?,
            "broker_proxies": r,
            "ecs": self.ecs.objects_profile_full()?,
            "ec_factories": self.ecs.factories_profile_full()?,
            "topics": self.topics_profile_full()?,
        }))
    }
}
