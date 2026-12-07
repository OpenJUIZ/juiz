use crate::prelude::*;
use juiz_sdk::anyhow::{anyhow, Context};
use juiz_sdk::connection_identifier::ConnectionIdentifier;
use juiz_sdk::connections::{ConnectionManifest, ConnectionProfile};
use juiz_sdk::manifests::ContainerIdentifier;
use juiz_sdk::geometry::{Pose, PoseStamped, Quaternion, Vector3};
use juiz_sdk::manifests::{
    CompositeManifest, ContainerProfile, PoseListenerManifest, ProcessProfile, TransformManifest,
};
use juiz_sdk::process_identifier::ProcessIdentifier;
use juiz_sdk::topic_identifier::TopicIdentifier;
use juiz_sdk::utils::check_corebroker_manifest;
use std::path::PathBuf;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use uuid::Uuid;

use crate::brokers::broker_proxy::{
    BrokerBrokerProxy, CompositeBrokerProxy, ConnectionBrokerProxy, ContainerBrokerProxy,
    ContainerProcessBrokerProxy, ExecutionContextBrokerProxy, ProcessBrokerProxy,
    SystemBrokerProxy, TopicBrokerProxy, TransformationsBrokerProxy, TypeBrokerProxy,
};
use crate::brokers::BrokerProxy;

use crate::core::CoreWorker;
use crate::core::SubSystemProxy;
use crate::core::SystemStorePtr;

mod brokers;
mod composites;
mod connections;
mod containers;
mod cross_system;
mod ecs;
mod models;
mod processes;
mod subsystems;
mod system;
mod topics;
mod transformations;
mod walk;

use subsystems::parse_uuid_value;
pub(crate) use cross_system::remote_container_id;

pub struct CoreBroker {
    core: ObjectCore,
    worker: CoreWorker,
    /// マスターシステム。星形につなぐと 1 つの System が複数の master を持つ (issue #478)
    master_system_proxies: Vec<SubSystemProxy>,
    subsystem_proxies: Vec<SubSystemProxy>,
    system_store: SystemStorePtr,
}

#[derive(Clone)]
pub struct CoreBrokerPtr {
    ptr: Arc<RwLock<CoreBroker>>,
}

unsafe impl Send for CoreBrokerPtr {}

/// System をまたぐ Transform の取り込みで、相手の System の `container/pose_state` を
/// BrokerProxy で呼ぶ口 (docs/spec/transformations.md §19.4)。
///
/// 取り込み用のスレッドから、登録所のロックの外で呼ばれる。CoreBroker は読み出しのロックで
/// BrokerProxy を探す間だけ持ち、相手への問い合わせはロックを外して行う。
struct CoreBrokerPoseStateFetcher {
    core_broker: std::sync::Weak<RwLock<CoreBroker>>,
}

impl crate::transformations::PoseStateFetcher for CoreBrokerPoseStateFetcher {
    fn fetch(
        &self,
        source: &ContainerIdentifier,
        query: &crate::transformations::api_types::PoseStateQuery,
    ) -> JuizResult<Value> {
        let cb = self.core_broker.upgrade().ok_or_else(|| {
            anyhow!(JuizError::ObjectLockError {
                target: "CoreBroker (already dropped)".to_owned()
            })
        })?;
        let bp = {
            let cb = cb.read().map_err(|_| {
                anyhow!(JuizError::ObjectLockError {
                    target: "CoreBrokerPtr".to_owned()
                })
            })?;
            cb.worker()
                .broker_proxy(&source.broker_type_name, &source.broker_name, true)?
        };
        let result = juiz_borrow(&bp)?.container_pose_state(query);
        result
    }
}

impl CoreBrokerPtr {
    pub fn new(core_broker: CoreBroker) -> Self {
        let ptr = Arc::new(RwLock::new(core_broker));
        let fetcher = Arc::new(CoreBrokerPoseStateFetcher {
            core_broker: Arc::downgrade(&ptr),
        });
        if let Ok(cb) = ptr.read() {
            if let Err(e) = cb.transformations().set_pose_state_fetcher(fetcher) {
                log::error!("setting PoseStateFetcher failed: {e}");
            }
        }
        Self { ptr }
    }
    pub fn lock(&self) -> JuizResult<RwLockReadGuard<CoreBroker>> {
        self.ptr.read().or_else(|_| {
            Err(anyhow!(JuizError::ObjectLockError {
                target: "CoreBrokerPtr".to_owned()
            }))
        })
    }

    pub fn lock_mut(&self) -> JuizResult<RwLockWriteGuard<CoreBroker>> {
        self.ptr.write().or_else(|_| {
            Err(anyhow!(JuizError::ObjectLockError {
                target: "CoreBrokerPtr".to_owned()
            }))
        })
    }
}

impl CoreBroker {
    /// 呼び出し時の型検査 (conf の `option.type_check.on_call` が true のときだけ、issue #193)
    pub(super) fn check_call_types(&self, process: &ProcessPtr, args: &CapsuleMap) -> JuizResult<()> {
        if !crate::types::type_check_on_call_enabled(self.worker().store().manifest_ref()) {
            return Ok(());
        }
        let profile = process.lock()?.profile()?;
        crate::types::check_call_arguments(&profile, args)
    }

    /// p_apply で拘束する値の型検査 (呼び出し時の検査と同じく conf で入れる)
    pub(super) fn check_p_apply_type(
        &self,
        process: &ProcessPtr,
        arg_name: &str,
        value: &CapsulePtr,
    ) -> JuizResult<()> {
        if !crate::types::type_check_on_call_enabled(self.worker().store().manifest_ref()) {
            return Ok(());
        }
        let profile = process.lock()?.profile()?;
        crate::types::check_argument_value(&profile, arg_name, value)
    }

    pub fn new(manifest: Value, system_store: SystemStorePtr) -> JuizResult<CoreBroker> {
        let uuid = system_store.uuid()?;
        let worker = CoreWorker::new(uuid, manifest.clone());
        let core = ObjectCore::create(JuizObjectClass::BrokerProxy("CoreBroker"), "core", "core");
        check_corebroker_manifest(manifest)?;
        Ok(CoreBroker {
            worker,
            core,
            master_system_proxies: Vec::new(),
            subsystem_proxies: Vec::new(),
            system_store,
        })
    }

    /// Transformations の登録所 (issue #370)
    pub(super) fn transformations(&self) -> &crate::transformations::Transformations {
        &self.worker.store().transformations
    }

    /// core_store の containers に、写しを取りに来ている別 System (`remote_children`) を足す。
    /// 管理画面が system/profile だけで「別 System の子あり」の印を出せるように (transformations.md §19.14)
    pub(super) fn add_remote_children(&self, core_store: &mut Value) -> JuizResult<()> {
        let Some(containers) = core_store.get_mut("containers").and_then(|v| v.as_array_mut()) else {
            return Ok(());
        };
        for c in containers.iter_mut() {
            let Some(id) = c.get("identifier").and_then(|v| v.as_str()).map(str::to_owned) else {
                continue;
            };
            if let Some(rc) = self.transformations().remote_children(&id)? {
                get_hashmap_mut(c)?.insert("remote_children".to_owned(), rc);
            }
        }
        Ok(())
    }

    pub fn worker(&self) -> &CoreWorker {
        &self.worker
    }

    pub fn worker_mut(&mut self) -> &mut CoreWorker {
        &mut self.worker
    }

    pub fn system_store(&self) -> &SystemStorePtr {
        &self.system_store
    }

    pub fn system_store_mut(&mut self) -> &mut SystemStorePtr {
        &mut self.system_store
    }

    /// つないでいる System (マスターシステムとサブシステム)。マスターシステムが先
    pub(super) fn connected_systems(&self) -> impl Iterator<Item = &SubSystemProxy> {
        self.master_system_proxies
            .iter()
            .chain(self.subsystem_proxies.iter())
    }

    /// つないでいる System (mastersystem・subsystems) の uuid と、つないでいるブローカーの種類・名前
    /// (docs/spec/naming.md §12.4 の naming/list?connected=true)
    pub(crate) fn connected_system_brokers(&self) -> Vec<(String, String, String)> {
        self.connected_systems()
            .filter_map(|s| {
                let bp = s.broker_proxy();
                let bp = juiz_borrow(&bp).ok()?;
                Some((
                    s.uuid().to_string(),
                    bp.type_name().to_owned(),
                    bp.name().to_owned(),
                ))
            })
            .collect()
    }

    /// この System の UUID
    pub(super) fn my_uuid(&self) -> JuizResult<Uuid> {
        Ok(Uuid::parse_str(
            self.system_uuid()?
                .as_str()
                .ok_or_else(|| anyhow!("system uuid is not a string"))?,
        )?)
    }

    pub(super) fn find_subsystem_by_uuid(&self, uuid: Uuid) -> Option<SubSystemProxy> {
        self.connected_systems()
            .find(|ssp| ssp.uuid() == &uuid)
            .cloned()
    }

    pub fn create_broker_proxy(
        &self,
        broker_manifest: Value,
    ) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        self.system_store
            .create_broker_proxy(self.worker(), &broker_manifest)
    }

    pub fn reserve_master_broker(&mut self, master_info: Value) -> JuizResult<bool> {
        log::trace!("reserve_master_broker({master_info:}) called");
        self.worker_mut().reserve_master_broker(master_info)
    }
}

impl JuizObjectCoreHolder for CoreBroker {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for CoreBroker {
    fn profile_full(&self) -> JuizResult<Value> {
        let mut core_store = self.worker().store().profile_full()?;
        self.add_remote_children(&mut core_store)?;
        let v = obj_merge(
            self.core.profile_full()?,
            &jvalue!({
                "core_store" : core_store,
            }),
        )?;
        // マスターシステムは複数持てるので配列 (issue #478)
        let master_profiles = self
            .master_system_proxies
            .iter()
            .map(|p| p.profile_full())
            .collect::<JuizResult<Vec<Value>>>()?;
        let subsystem_profiles = self
            .subsystem_proxies
            .iter()
            .map(|p| p.profile_full())
            .collect::<JuizResult<Vec<Value>>>()?;
        let mut v = obj_merge(v, &jvalue!({
            "system_store" : self.system_store.profile_full()?,
            "mastersystem": master_profiles,
            "subsystems": subsystem_profiles
        }))?;
        // juiz run でパッケージから起動したときは、その名前と版を載せる (docs/spec/app-package.md §10.1)
        if let Some(package) = self.worker().store().manifest_ref().get("package") {
            get_hashmap_mut(&mut v)?.insert("package".to_owned(), package.clone());
        }
        // OTel の決めた値 (docs/spec/telemetry.md §4.1)。option.telemetry を書いたときだけ
        if let Some(t) = self
            .worker()
            .store()
            .manifest_ref()
            .get("option")
            .and_then(|o| o.get("telemetry"))
        {
            get_hashmap_mut(&mut v)?.insert("option".to_owned(), jvalue!({ "telemetry": t }));
        }
        Ok(v)
    }
}

impl BrokerProxy for CoreBroker {
    fn is_in_charge_for_process(&self, id: &Identifier) -> JuizResult<bool> {
        Ok(self.worker().store().processes.get(id).is_ok())
    }
}

unsafe impl Send for CoreBroker {}
// BrokerProxy は Sync を求める (issue #362、プロキシを RwLock の read で同時に使うため)。
// CoreBroker は CoreBrokerPtr の RwLock の read で前から複数スレッドから同時に参照されている
// (CoreBrokerPtr は unsafe impl Send)。ここで Sync を付けても実行時の振る舞いは変わらない。
unsafe impl Sync for CoreBroker {}
