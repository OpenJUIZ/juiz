use super::buffer_object_collection::BufferObjectCollection;
use super::mutex_object_collection::MutexObjectCollection;
use super::object_collection::ObjectCollection;
use std::collections::HashMap;

use crate::core::{container_profile_value, process_profile_value};
use crate::ecs::{
    execution_context_function::ExecutionContextFunction,
    execution_context_holder_factory::ExecutionContextHolderFactory,
};
use crate::prelude::*;
use crate::topics::TopicPtr;

use juiz_sdk::anyhow::{self, anyhow};
use juiz_sdk::manifests::ContainerIdentifier;
use juiz_sdk::manifests::ContainerProfile;
use juiz_sdk::process_identifier::ProcessIdentifier;
use juiz_sdk::topic_identifier::TopicIdentifier;

// #[derive(Debug)]
pub struct CoreStore {
    manifest: Value,
    broker_factories_manifests: HashMap<Identifier, Value>,
    brokers_manifests: Vec<BrokerProfile>,
    pub topics: HashMap<Identifier, TopicPtr>,
    /// conf の topics: の共有メモリの設定 (解決した Topic の名前 → 設定)。Topic を作るときに当てる
    pub topic_settings: HashMap<String, crate::topics::SharedMemoryConfig>,
    /// C ABI のブローカーの Topic の口 (docs/spec/broker-plugin-abi.md §16.4)
    pub topic_ports: Vec<std::sync::Arc<dyn crate::topics::TopicPort>>,
    /// C ABI のブローカーの Process の口 (docs/spec/broker-plugin-abi.md §17.4)
    pub(crate) service_ports: Vec<std::sync::Arc<crate::brokers::cabi_service::CabiServicePort>>,

    pub processes: Box<ObjectCollection<ProcessPtr, ProcessFactoryPtr>>,
    pub containers: Box<ObjectCollection<ContainerPtr, ContainerFactoryPtr>>,
    pub container_processes: Box<ObjectCollection<ProcessPtr, ContainerProcessFactoryPtr>>,
    pub ecs:
        Box<MutexObjectCollection<dyn ExecutionContextFunction, ExecutionContextHolderFactory>>,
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
    pub fn new(manifest: Value) -> CoreStore {
        let transformations = crate::transformations::Transformations::new();
        let models = crate::models::ContainerModels::new();
        // ContainerProcess からの 3D モデルの差し替えは Transformations の口を通る (container-model.md §13.2)
        let _ = transformations.set_models(&models);
        CoreStore {
            manifest,
            brokers_manifests: Vec::new(),
            broker_proxies: BufferObjectCollection::new("broker_proxy"),
            broker_factories_manifests: HashMap::new(),
            topics: HashMap::new(),
            topic_settings: HashMap::new(),
            topic_ports: Vec::new(),
            service_ports: Vec::new(),
            //processes: RwObjectCollection::new("process"),
            processes: ObjectCollection::new("process"),
            //containers: RwObjectCollection::new("container"),
            containers: ObjectCollection::new("container"),
            //container_processes: RwObjectCollection::new("container_process"),
            container_processes: ObjectCollection::new("container_process"),
            ecs: MutexObjectCollection::new("ecs"),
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
        self.topics
            .values()
            .into_iter()
            .map(|topic| topic.name().to_owned().try_into())
            .collect()
    }

    pub fn topics_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.topics
            .values()
            .into_iter()
            .map(|t| t.profile())
            .collect()
    }

    pub fn processes_profile_full(&self) -> JuizResult<Vec<Value>> {
        log::trace!("process_profile() called");
        self.processes
            .objects()
            .iter()
            .map(|(_k, c)| {
                c.lock()
                    .and_then(|co| process_profile_value(&co.profile()?))
            })
            .collect()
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
    /// Container 自身の profile の processes は空のままなので、store から集める (issue #112)
    pub fn container_profile(&self, container: &ContainerPtr) -> JuizResult<ContainerProfile> {
        // ContainerProcess の profile は Container を参照するので、Container のロックは先に外す
        let mut profile = { container.lock()?.profile()? };
        let mut processes = Vec::new();
        for (_k, cp) in self.container_processes.objects().iter() {
            let p = cp.lock()?.profile()?;
            let same_type =
                p.container_type.is_none() || p.container_type.as_ref() == Some(&profile.type_name);
            if p.container_name == profile.manifest.name && same_type {
                processes.push(p);
            }
        }
        processes.sort_by(|a, b| a.name.cmp(&b.name));
        profile.processes = processes;
        Ok(profile)
    }

    pub fn container_processes_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.container_processes
            .objects()
            .iter()
            .map(|(_k, c)| {
                c.lock()
                    .and_then(|co| process_profile_value(&co.profile()?))
            })
            .collect()
    }

    pub fn processes_id(&self) -> Vec<ProcessIdentifier> {
        log::debug!("process_id()が呼ばれました");
        self.processes
            .objects()
            .iter()
            .map(|(_k, c)| c.identifier())
            .collect()
    }

    pub fn containers_id(&self) -> Vec<ContainerIdentifier> {
        self.containers
            .objects()
            .iter()
            .map(|(_k, c)| c.identifier().clone())
            .collect()
    }

    pub fn container_processes_id(&self) -> Vec<ProcessIdentifier> {
        self.container_processes
            .objects()
            .iter()
            .map(|(_k, c)| c.identifier())
            .collect()
    }

    pub fn process_factories_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.processes
            .factories()
            .iter()
            .map(|(_k, c)| {
                c.lock()
                    .or_else(|e| {
                        Err(anyhow!(JuizError::ObjectLockError {
                            target: e.to_string()
                        }))
                    })
                    .and_then(|co| co.profile_full())
            })
            .collect()
    }

    pub fn container_factories_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.containers
            .factories()
            .iter()
            .map(|(_k, c)| {
                c.lock()
                    .or_else(|e| {
                        Err(anyhow!(JuizError::ObjectLockError {
                            target: e.to_string()
                        }))
                    })
                    .and_then(|co| co.profile_full())
            })
            .collect()
    }

    pub fn container_process_factories_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.container_processes
            .factories()
            .iter()
            .map(|(_k, c)| {
                c.lock()
                    .or_else(|e| {
                        Err(anyhow!(JuizError::ObjectLockError {
                            target: e.to_string()
                        }))
                    })
                    .and_then(|co| co.profile_full())
            })
            .collect()
    }

    pub fn profile_full(&self) -> JuizResult<Value> {
        let r = self.broker_proxies.list_ids()?;
        Ok(jvalue!({
            "process_factories": self.process_factories_profile_full()?,
            "container_factories": self.container_factories_profile_full()?,
            "container_process_factories": self.container_process_factories_profile_full()?,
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
