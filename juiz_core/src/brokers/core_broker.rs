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

mod cross_system;
mod models;
pub(crate) use cross_system::remote_container_id;

#[allow(unused)]
// #[derive(Debug)]
pub struct CoreBroker {
    core: ObjectCore,
    manifest: Value,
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

/// 再帰の一覧の計画 (issue #559)
pub(crate) struct WalkPlan {
    /// たどる相手 (つながった System の木の子) と、それぞれに渡す via
    pub(crate) targets: Vec<(SubSystemProxy, Vec<Uuid>)>,
    /// 木と通ってきた System の UUID 全部
    pub(crate) all: Vec<Uuid>,
    /// つながった System への BrokerProxy の (type_name, name)
    pub(crate) connected: Vec<(String, String)>,
}

impl WalkPlan {
    /// System の API (CLI が使う System::process_list など) が、ストアの BrokerProxy へ問い合わせるときの via。
    /// 木の子ならその via、木の子でないつながった System (ほかの子の下で出る) なら None (問い合わせない)、
    /// つながった System でない BrokerProxy (CLI からサーバーへなど) なら全部
    pub(crate) fn via_for(&self, bp: &dyn BrokerProxy) -> Option<Vec<Uuid>> {
        let key = (bp.type_name().to_owned(), bp.name().to_owned());
        for (ssp, via) in self.targets.iter() {
            let target = ssp.broker_proxy();
            let same = juiz_borrow(&target)
                .map(|t| t.type_name() == key.0 && t.name() == key.1)
                .unwrap_or(false);
            if same {
                return Some(via.clone());
            }
        }
        if self.connected.contains(&key) {
            return None;
        }
        Some(self.all.clone())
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

    /// サブシステムの追加。相手への問い合わせはロックを外して行う (issue #159)。
    pub fn system_add_subsystem(&self, profile: Value) -> JuizResult<Value> {
        log::trace!("【呼出】CoreBrokerPtr::system_add_subsystem({profile})");
        let plan = self.lock()?.prepare_add_subsystem(profile)?;
        let uuid = plan.query_uuid()?;
        self.lock()?.check_subsystem_not_registered(&uuid)?;
        plan.negotiate()?;
        self.lock_mut()?.finish_add_subsystem(&plan, uuid)?;
        Ok(plan.profile)
    }

    /// マスターシステムの追加。相手への問い合わせはロックを外して行う (issue #159)。
    pub fn system_add_mastersystem(&self, profile: Value) -> JuizResult<Value> {
        log::trace!("【呼出】CoreBrokerPtr::system_add_mastersystem({profile})");
        let plan = self.lock()?.prepare_add_mastersystem(profile)?;
        let uuid = plan.negotiate()?;
        self.lock_mut()?.finish_add_mastersystem(&plan, uuid)?;
        Ok(plan.profile)
    }

    /// つないでいるマスターシステムとサブシステムを忘れる。
    /// 終了処理が走らずに止まったとき (強制終了など) を再現するテスト用 (issue #303)
    #[doc(hidden)]
    pub fn forget_connected_systems(&self) -> JuizResult<()> {
        let mut cb = self.lock_mut()?;
        cb.master_system_proxies.clear();
        cb.subsystem_proxies.clear();
        Ok(())
    }

    /// つないでいるマスターシステムとサブシステムに、自分の登録を外してもらう (issue #303)。
    /// System の終了処理から呼ぶ。
    ///
    /// 相手が先に止まっているなどで届かなくても終了処理を続けられるように、エラーは返さずログだけ出す。
    pub fn leave_connected_systems(&self) -> JuizResult<()> {
        let (peers, my_uuid) = {
            let mut cb = self.lock_mut()?;
            let mut peers: Vec<SubSystemProxy> = Vec::new();
            let masters: Vec<SubSystemProxy> = cb.master_system_proxies.drain(..).collect();
            for ssp in masters.into_iter().chain(cb.subsystem_proxies.drain(..)) {
                if !peers.iter().any(|p| p.uuid() == ssp.uuid()) {
                    peers.push(ssp);
                }
            }
            (peers, cb.system_store.uuid()?)
        };
        // 相手への問い合わせはロックを外して行う (issue #159 と同じ理由)
        for peer in peers {
            log::debug!(
                "System({})に、このシステム({my_uuid})の登録を外すよう伝えます。",
                peer.uuid()
            );
            let result = juiz_write(&peer.broker_proxy())
                .and_then(|mut bp| bp.system_remove_subsystem(my_uuid));
            match result {
                Ok(_) => log::info!(
                    "System({})からこのシステム({my_uuid})の登録を外しました。",
                    peer.uuid()
                ),
                Err(e) => log::warn!(
                    "System({})からこのシステム({my_uuid})の登録を外せませんでした。{e}",
                    peer.uuid()
                ),
            }
        }
        Ok(())
    }
}

impl CoreBroker {
    /// 呼び出し時の型検査 (conf の `option.type_check.on_call` が true のときだけ、issue #193)
    fn check_call_types(&self, process: &ProcessPtr, args: &CapsuleMap) -> JuizResult<()> {
        if !crate::types::type_check_on_call_enabled(self.worker().store().manifest_ref()) {
            return Ok(());
        }
        let profile = process.lock()?.profile()?;
        crate::types::check_call_arguments(&profile, args)
    }

    /// p_apply で拘束する値の型検査 (呼び出し時の検査と同じく conf で入れる)
    fn check_p_apply_type(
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
        Ok(CoreBroker {
            worker: CoreWorker::new(uuid, manifest.clone()),
            core: ObjectCore::create(JuizObjectClass::BrokerProxy("CoreBroker"), "core", "core"),
            manifest: check_corebroker_manifest(manifest)?,
            master_system_proxies: Vec::new(),
            subsystem_proxies: Vec::new(),
            system_store,
        })
    }

    /// Transformations の登録所 (issue #370)
    fn transformations(&self) -> &crate::transformations::Transformations {
        &self.worker.store().transformations
    }

    /// core_store の containers に、写しを取りに来ている別 System (`remote_children`) を足す。
    /// 管理画面が system/profile だけで「別 System の子あり」の印を出せるように (transformations.md §19.14)
    fn add_remote_children(&self, core_store: &mut Value) -> JuizResult<()> {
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
    fn connected_systems(&self) -> impl Iterator<Item = &SubSystemProxy> {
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
    fn my_uuid(&self) -> JuizResult<Uuid> {
        Ok(Uuid::parse_str(
            self.system_uuid()?
                .as_str()
                .ok_or_else(|| anyhow!("system uuid is not a string"))?,
        )?)
    }

    /// 再帰の一覧でたどる相手と、それぞれに渡す via (issue #559)。
    ///
    /// 先に [`SystemBrokerProxy::system_walk_via`] でつながった System の木 (深さ優先、同じ System は 1 度だけ) を作り、
    /// 木の子だけをたどる。子に渡す via は「木と通ってきた System の全部」から「その子の下の木」を除いたもの。
    /// 子はその via で自分の下の木だけをたどるので、輪があっても同じ System の一覧は 1 度しか出ない
    fn list_walk_targets(&self) -> JuizResult<Vec<(SubSystemProxy, Vec<Uuid>)>> {
        Ok(self.walk_plan()?.targets)
    }

    /// recursive のときだけ [`Self::walk_plan`] を作る。そうでなければ空の計画 (via は空)
    pub(crate) fn walk_plan_if(&self, recursive: bool) -> JuizResult<WalkPlan> {
        if recursive {
            self.walk_plan()
        } else {
            Ok(WalkPlan {
                targets: Vec::new(),
                all: Vec::new(),
                connected: Vec::new(),
            })
        }
    }

    /// 再帰の一覧の計画 (issue #559)。[`Self::list_walk_targets`] を参照
    pub(crate) fn walk_plan(&self) -> JuizResult<WalkPlan> {
        let via = crate::brokers::walk::current_via();
        let tree = self.system_walk_via(&via)?;
        let mut all = via.clone();
        crate::brokers::walk::collect_tree_uuids(&tree, &mut all);
        let mut targets = Vec::new();
        for child in tree["children"].as_array().into_iter().flatten() {
            let Some(uuid) = child["uuid"].as_str().and_then(|u| Uuid::parse_str(u).ok()) else {
                continue;
            };
            let Some(ssp) = self.connected_systems().find(|s| s.uuid() == &uuid) else {
                continue;
            };
            let mut below = Vec::new();
            crate::brokers::walk::collect_tree_uuids(child, &mut below);
            let next_via = all.iter().filter(|u| !below.contains(u)).cloned().collect();
            targets.push((ssp.clone(), next_via));
        }
        let connected = self
            .connected_systems()
            .map(|s| -> JuizResult<(String, String)> {
                let bp = s.broker_proxy();
                let bp = juiz_borrow(&bp)?;
                Ok((bp.type_name().to_owned(), bp.name().to_owned()))
            })
            .collect::<JuizResult<Vec<_>>>()?;
        Ok(WalkPlan {
            targets,
            all,
            connected,
        })
    }

    /// 再帰の一覧で、相手 1 つ分を取る。via を置いて問い合わせ、失敗は警告にして空にする
    /// (止まっている System があっても一覧は出す、issue #559)
    fn list_from<T>(
        ssp: &SubSystemProxy,
        next_via: &[Uuid],
        what: &str,
        f: impl FnOnce(&dyn BrokerProxy) -> JuizResult<Vec<T>>,
    ) -> Vec<T> {
        let bp = ssp.broker_proxy();
        let result = juiz_borrow(&bp).and_then(|bp| {
            crate::brokers::walk::with_via(next_via, || f(&*bp))
        });
        match result {
            Ok(v) => v,
            Err(e) => {
                log::warn!("【{what}】つながった System({ssp})の一覧を取得できませんでした。エラーは({e})");
                Vec::new()
            }
        }
    }

    fn find_subsystem_by_uuid(&self, uuid: Uuid) -> Option<SubSystemProxy> {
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
        // let broker_type = obj_get_str(&master_info, "broker_type");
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
        let mut v = obj_merge(v, &jvalue!({
            "system_store" : self.system_store.profile_full()?,
            "mastersystem": master_profiles,
            "subsystems": self.subsystem_proxies.iter().map(|p|{p.profile_full().unwrap()}).collect::<Vec<Value>>()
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

impl SystemBrokerProxy for CoreBroker {
    fn system_profile(&self) -> JuizResult<Value> {
        log::trace!("【呼出】system_profile() called");
        let result = self.profile_full();
        result
    }

    fn system_walk_via(&self, via: &[Uuid]) -> JuizResult<Value> {
        log::trace!("【呼出】system_walk_via({via:?}) called");
        let my_uuid = self.my_uuid()?;
        let mut visited: Vec<Uuid> = via.to_vec();
        if !visited.contains(&my_uuid) {
            visited.push(my_uuid);
        }
        let mut children: Vec<Value> = Vec::new();
        for ssp in self.connected_systems() {
            if visited.contains(ssp.uuid()) {
                continue;
            }
            visited.push(ssp.uuid().clone());
            let bp = ssp.broker_proxy();
            let child = match juiz_borrow(&bp).and_then(|bp| bp.system_walk_via(&visited)) {
                Ok(tree) => {
                    crate::brokers::walk::collect_tree_uuids(&tree, &mut visited);
                    tree
                }
                Err(e) => {
                    // 答えない System や、system/walk の無い古い juiz は、下をたどらない葉にする
                    log::debug!("【system_walk_via】つながった System({ssp})の木を取得できませんでした。エラーは({e})");
                    jvalue!({ "uuid": ssp.uuid().to_string(), "children": [] })
                }
            };
            children.push(child);
        }
        Ok(jvalue!({ "uuid": my_uuid.to_string(), "children": children }))
    }

    fn system_profile_recursive_via(&self, via: &[Uuid]) -> JuizResult<Value> {
        log::trace!("【呼出】system_profile_recursive_via({via:?}) called");
        let mut v = self.profile_full()?;
        // この System が持つ接続。両端が別の System の接続は、両方の System に現れる
        let connections = self
            .worker()
            .connection_profile_list()?
            .into_iter()
            .map(|p| -> JuizResult<Value> {
                let id: ConnectionIdentifier = p.clone().into();
                let mut cv = serde_json::to_value(p)?;
                get_hashmap_mut(&mut cv)?
                    .insert("identifier".to_owned(), jvalue!(Into::<String>::into(id)));
                Ok(cv)
            })
            .collect::<JuizResult<Vec<Value>>>()?;
        // つながった System は、マスターシステムもサブシステムも中身を取りに行く (issue #559)。
        // 通ってきた System と、ここまでに中身を取った System には問い合わせない (輪で止まらないように)。
        // 取れなければ BrokerProxy の profile に error を添える
        let my_uuid = self.my_uuid()?;
        let mut visited: Vec<Uuid> = via.to_vec();
        if !visited.contains(&my_uuid) {
            visited.push(my_uuid);
        }
        let mut walk = |ssp: &SubSystemProxy| -> JuizResult<Value> {
            let bp = ssp.broker_proxy();
            let bp = juiz_borrow(&bp)?;
            let proxy_profile = bp.profile_full()?;
            if visited.contains(ssp.uuid()) {
                return obj_merge(
                    proxy_profile,
                    &jvalue!({ "visited": true, "system_uuid": ssp.uuid().to_string() }),
                );
            }
            visited.push(ssp.uuid().clone());
            Ok(match bp.system_profile_recursive_via(&visited) {
                Ok(mut sub) => {
                    crate::brokers::walk::collect_system_uuids(&sub, &mut visited);
                    get_hashmap_mut(&mut sub)?.insert("broker_proxy".to_owned(), proxy_profile);
                    sub
                }
                Err(e) => {
                    log::error!("【system_profile_recursive】つながった System({ssp})の profile を取得できませんでした。エラーは({e})");
                    obj_merge(
                        proxy_profile,
                        &jvalue!({ "error": e.to_string(), "system_uuid": ssp.uuid().to_string() }),
                    )?
                }
            })
        };
        let masters = self
            .master_system_proxies
            .iter()
            .map(&mut walk)
            .collect::<JuizResult<Vec<Value>>>()?;
        let subsystems = self
            .subsystem_proxies
            .iter()
            .map(&mut walk)
            .collect::<JuizResult<Vec<Value>>>()?;
        let map = get_hashmap_mut(&mut v)?;
        map.insert("connections".to_owned(), connections.into());
        map.insert("mastersystem".to_owned(), masters.into());
        map.insert("subsystems".to_owned(), subsystems.into());
        Ok(v)
    }

    fn system_filesystem_list(&self, path_buf: PathBuf) -> JuizResult<Value> {
        log::trace!("【呼出】system_filesystem_list({path_buf:?})");
        if path_buf.is_relative() {
            let cwd = std::env::current_dir()?;
            let mut entries = std::fs::read_dir(path_buf.clone())?
                .map(|res| {
                    res.map(|e| {
                        jvalue!({
                            "path": cwd.join(e.path().to_str().unwrap()),
                            "is_dir": e.path().is_dir()
                        })
                    })
                    .or::<JuizError>(Ok(jvalue!("Error")))
                    .unwrap()
                })
                .collect::<Vec<Value>>();
            entries.push(jvalue!({
                //"path": ".",
                "is_dir": true,
                "path": std::env::current_dir()?.join(path_buf)
            }));
            Ok(entries.into())
        } else {
            let entries = std::fs::read_dir(path_buf.clone())?
                .map(|res| {
                    res.map(|e| {
                        jvalue!({
                            "path": e.path().to_str().unwrap(),
                            "is_dir": e.path().is_dir()
                        })
                    })
                    .or::<JuizError>(Ok(jvalue!("Error")))
                    .unwrap()
                })
                .collect::<Vec<Value>>();
            Ok(entries.into())
        }
    }

    /// サブシステムの追加
    ///
    /// 自分のロックを持ったまま相手に問い合わせることになるので、HTTP などから呼ぶときは
    /// ロックを外して問い合わせる [`CoreBrokerPtr::system_add_subsystem`] を使う (issue #159)。
    fn system_add_subsystem(&mut self, profile: Value) -> JuizResult<Value> {
        log::trace!("【呼出】system_add_subsystem({profile})");
        let plan = self.prepare_add_subsystem(profile)?;
        let uuid = plan.query_uuid()?;
        self.check_subsystem_not_registered(&uuid)?;
        plan.negotiate()?;
        self.finish_add_subsystem(&plan, uuid)?;
        Ok(plan.profile)
    }

    fn system_uuid(&self) -> JuizResult<Value> {
        Ok(jvalue!(self.system_store.uuid()?.to_string()))
    }

    /// マスターシステムの追加
    ///
    /// [`CoreBroker::system_add_subsystem`] と同じく、HTTP などから呼ぶときは
    /// [`CoreBrokerPtr::system_add_mastersystem`] を使う (issue #159)。
    fn system_add_mastersystem(&mut self, profile: Value) -> JuizResult<Value> {
        log::trace!("【呼出】system_add_mastersystem({profile})");
        let plan = self.prepare_add_mastersystem(profile)?;
        let uuid = plan.negotiate()?;
        self.finish_add_mastersystem(&plan, uuid)?;
        Ok(plan.profile)
    }

    /// サブシステムの登録を外す (issue #303)
    ///
    /// subsystems の一覧・マスターシステム・各 Topic の転送先から外し、そのために作った BrokerProxy も
    /// ほかで使っていなければ外す。どこにも登録されていない UUID ならエラー。
    fn system_remove_subsystem(&mut self, uuid: Uuid) -> JuizResult<Value> {
        log::trace!("【呼出】system_remove_subsystem({uuid})");
        // その System から取り込んでいた写しを消す。Transform は残す (transformations.md §19.6)
        if let Err(e) = self
            .transformations()
            .remove_remote_system(&uuid.to_string())
        {
            log::error!("dropping replicas of System({uuid}) failed: {e}");
        }
        let mut removed: Vec<SubSystemProxy> = Vec::new();
        if let Some(index) = self
            .subsystem_proxies
            .iter()
            .position(|ssp| ssp.uuid() == &uuid)
        {
            removed.push(self.subsystem_proxies.remove(index));
        }
        // juiz run のアプリのように相手が conf の subsystems にこちらを書いてつないだときは、
        // こちらは相手をマスターシステムとして登録しているので、そちらも外す
        if let Some(index) = self
            .master_system_proxies
            .iter()
            .position(|m| m.uuid() == &uuid)
        {
            removed.push(self.master_system_proxies.remove(index));
        }
        // Topic の転送先はいつも探す (サブシステムでもマスターシステムでもない System が残っていることもある)
        let mut removed_from_topics = Vec::new();
        for (name, topic) in self.worker().store().topics.iter() {
            if let Some(ssp) = topic.remove_subscriber_subsystem(&uuid)? {
                log::debug!("Topic({name}): System(uuid={uuid}) is removed from the destinations.");
                removed_from_topics.push(ssp);
            }
        }
        if removed.is_empty() && removed_from_topics.is_empty() {
            log::debug!("system_remove_subsystem: System(uuid={uuid}) is not registered.");
            return Err(anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: format!("subsystem({uuid})")
            }));
        }
        let profile = removed
            .first()
            .and_then(|ssp| ssp.profile_full().ok())
            .unwrap_or(Value::Null);
        // BrokerProxy は、同じ相手を指すサブシステムやマスターシステムが残っていなければ外す
        for ssp in removed.iter().chain(removed_from_topics.iter()) {
            let bp_id = juiz_borrow(&ssp.broker_proxy())?.identifier().clone();
            let still_used = self
                .connected_systems()
                .any(|other| {
                    juiz_borrow(&other.broker_proxy())
                        .map(|b| *b.identifier() == bp_id)
                        .unwrap_or(false)
                });
            if !still_used {
                self.worker()
                    .store()
                    .broker_proxies
                    .deregister_by_id(&bp_id);
            }
        }
        log::info!("System(uuid={uuid}) is removed from subsystems / mastersystem.");
        Ok(jvalue!({"uuid": uuid.to_string(), "broker_proxy": profile}))
    }

    fn system_load_process(&mut self, language: String, filepath: String) -> JuizResult<Value> {
        log::trace!("【呼出】system_load_process({language}, {filepath})");
        self.worker_mut().load_process_factory(language, filepath)
    }

    fn system_load_container(&mut self, language: String, filepath: String) -> JuizResult<Value> {
        log::trace!("【呼出】system_load_container({language}, {filepath})");
        self.worker_mut().load_container_factory(language, filepath)
    }

    fn system_load_container_process(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】system_load_container_process({language}, {filepath})");
        self.worker_mut()
            .load_container_process_factory(language, filepath)
    }

    fn system_load_component(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<ComponentManifest> {
        log::trace!("【呼出】system_load_component({language}, {filepath})");
        self.worker_mut().load_component(language, filepath)
    }
}

/// サブシステムの追加のうち、自分のロックを持って準備した分 (issue #159)。
///
/// 相手への問い合わせ ([`AddSubsystemPlan::query_uuid`], [`AddSubsystemPlan::negotiate`]) はロックを外して行う。
/// ロックを持ったまま問い合わせると、その間に相手から来た list などの再帰的な問い合わせが自分のロック待ちになり、
/// 互いの応答を待って止まる。
pub(crate) struct AddSubsystemPlan {
    profile: Value,
    /// mastersystem 情報付きのリクエスト (相手が add_mastersystem の中から送ってきた確認) か
    confirmation_request: bool,
    uuid_value: Option<Value>,
    bp: Arc<RwLock<dyn BrokerProxy>>,
    my_uuid: Uuid,
    /// 自分が持っているブローカーの (type_name, name)
    my_brokers: Vec<(String, String)>,
}

impl AddSubsystemPlan {
    /// 相手の UUID を得る。profile に含まれていなければ相手に問い合わせる。
    fn query_uuid(&self) -> JuizResult<Uuid> {
        let uuid_value = match &self.uuid_value {
            Some(v) => v.clone(),
            None => {
                log::debug!("【system_add_subsystem】関数に渡されたprofileにuuidが含まれていません。サブシステムから直接UUIDを取得します。");
                juiz_borrow(&self.bp)?.system_uuid()?
            }
        };
        let uuid_str = uuid_value.as_str().unwrap();
        let uuid: Uuid = Uuid::parse_str(uuid_str).unwrap();
        log::debug!("【system_add_subsystem】UUID ({uuid_str}) 取得に成功しました。");
        Ok(uuid)
    }

    /// 相手のプロファイルを確かめ、確認のリクエストでなければ相手にマスター側の情報を送る。
    fn negotiate(&self) -> JuizResult<()> {
        let profile = &self.profile;
        let ssprofile = juiz_borrow(&self.bp)?
            .profile_full()
            .context("subsystem_proxy.broker_proxy().profile_full() in system_add_subsystem")?;
        log::info!("Added subsystem({})", ssprofile);

        // 相手にこちら側のBrokerの名前を教えるために検索
        // 自分が保持しているbrokerの中に、サブシステム追加時にリクエストがあった
        // type_nameと同じtype_nameを持っているものがいるかどうかを検索する
        // つまり、リクエストされたプロトコルに対応しているかどうかを確認している。
        let broker_type = ssprofile
            .as_object()
            .unwrap()
            .get("type_name")
            .unwrap()
            .as_str()
            .unwrap();
        let mut broker_name: Option<String> = None;
        for (broker_broker_type, name) in self.my_brokers.iter() {
            log::debug!("system includes broker ({broker_broker_type})");
            if broker_broker_type == broker_type {
                broker_name = Some(name.clone());
            }
        }
        if broker_name.is_none() {
            log::error!("Broker (type={broker_type}) can not be found.");
            return Err(anyhow!(JuizError::InvalidArgumentError {
                message: "system_add_subsystem() failed. Invalid argument".to_owned()
            }));
        }
        log::debug!("In system_add_subsystem({profile}), now connecting to subsystem({ssprofile}) with broker(type_name={broker_type})");
        // 確認のためのリクエストでなければ
        if !self.confirmation_request {
            log::debug!("In system_add_subsystem({profile}), this is NOT confirmation request.");
            // 相手にmaster側のproxyのbrokerのタイプや名前を教える
            let master_profile = jvalue!({
                "subsystem": {
                    "uuid": self.my_uuid.to_string(),
                    "broker_type": broker_type,
                    "broker_name": broker_name.unwrap(),
                }
            });
            log::info!("In system_add_subsystem({profile}), sending back master_profile: {master_profile:}");
            juiz_write(&self.bp)?
                .system_add_mastersystem(master_profile)
                .or_else(|e| {
                    log::error!("subsystem_proxy.broker_proxy().system_add_mastersystem() failed. Error: {e:?}");
                    Err(e)
                })?;
        }
        Ok(())
    }
}

/// マスターシステムの追加のうち、自分のロックを持って準備した分 (issue #159)。
///
/// [`AddSubsystemPlan`] と同じく、相手への問い合わせ ([`AddMastersystemPlan::negotiate`]) はロックを外して行う。
pub(crate) struct AddMastersystemPlan {
    profile: Value,
    uuid_value: Option<Value>,
    bp: Arc<RwLock<dyn BrokerProxy>>,
    my_uuid: Uuid,
    /// 自分が持っているブローカーの識別子
    my_broker_ids: Vec<String>,
}

impl AddMastersystemPlan {
    /// UUID が渡されていなければ、相手に自分をサブシステムとして登録させてから相手の UUID を得る。
    fn negotiate(&self) -> JuizResult<Uuid> {
        let uuid_value: Value = match &self.uuid_value {
            Some(v) => {
                log::debug!(
                    "【system_add_mastersystem】引数profileにuuid({v:})が含まれていました。"
                );
                v.clone()
            }
            None => {
                // サブシステムは未登録とみなしてUUIDを取得する
                log::debug!("【system_add_mastersystem】引数にuuidが含まれていません。これはアプリケーションから呼ばれた最初のリクエストと判断し、サブシステムに対してリクエストを送ります。");
                let mut b = juiz_write(&self.bp)?;
                let bprof = b.profile_full()?;
                let broker_type_name = bprof
                    .as_object()
                    .unwrap()
                    .get("type_name")
                    .unwrap()
                    .as_str()
                    .unwrap();
                let broker_prof = self
                    .my_broker_ids
                    .iter()
                    .find(|x| {
                        let idstruct: IdentifierStruct =
                            IdentifierStruct::from_broker_identifier(x).unwrap();
                        idstruct.broker_type_name == broker_type_name
                    })
                    .unwrap()
                    .clone();
                log::debug!("【system_add_mastersystem】broker_profileは{broker_prof:?}");
                let idstruct: IdentifierStruct =
                    IdentifierStruct::from_broker_identifier(&broker_prof).unwrap();

                let broker_name = idstruct.object_name;
                let request = jvalue!({
                "mastersystem": {
                    "uuid": self.my_uuid.to_string(),
                    "type_name": broker_type_name,
                    "name": broker_name,
                }});
                log::debug!("【system_add_mastersystem】BrokerProxy({bprof:}).system_add_subsystem({request:})を呼びます");
                let r = match b.system_add_subsystem(request) {
                    Ok(r) => Ok(r),
                    Err(e) => {
                        log::error!("【system_add_mastersystem】system_add_subsystem()が失敗。エラーは({e:?})");
                        Err(e)
                    }
                }?;
                log::debug!("【system_add_mastersystem】BrokerProxy.system_add_subsystem()が成功。結果は{r:}。再度UUIDを取得します。");
                b.system_uuid()?
            }
        };
        let uuid_str = uuid_value.as_str().unwrap();
        let uuid: Uuid = Uuid::parse_str(uuid_str).unwrap();
        log::debug!("【system_add_mastersystem】UUID({uuid_str})の取得に成功しました。");
        Ok(uuid)
    }
}

impl CoreBroker {
    /// サブシステムの追加の準備。相手には問い合わせない。
    fn prepare_add_subsystem(&self, profile: Value) -> JuizResult<AddSubsystemPlan> {
        // 相手方のBrokerProxyを作成し、相手のUUIDが渡されていればそれを使う。
        let (confirmation_request, uuid_value, bp) = match profile
            .as_object()
            .unwrap()
            .get("mastersystem")
        {
            Some(msv) => {
                log::debug!("【system_add_subsystem】渡されたprofileにmastersystem情報({msv:})が含まれていました。BrokerProxyを作成します。");
                let bp = self.system_store.create_broker_proxy(self.worker(), &msv)?;
                match msv.as_object().unwrap().get("uuid") {
                    Some(v) => Ok((true, Some(v.clone()), bp)),
                    None => {
                        log::error!("【system_add_subsystem】UUID取得に失敗しました。");
                        Err(anyhow!(JuizError::InvalidArgumentError {
                            message: "system_add_subsystem failed".to_owned()
                        }))
                    }
                }
            }
            None => {
                let bp = self
                    .system_store
                    .create_broker_proxy(self.worker(), &profile)?;
                Ok((false, None, bp))
            }
        }?;
        let my_brokers = self
            .worker()
            .store()
            .brokers_profile_full()?
            .iter()
            .map(|prof| (prof.type_name.clone(), prof.name.clone()))
            .collect();
        Ok(AddSubsystemPlan {
            profile,
            confirmation_request,
            uuid_value,
            bp,
            my_uuid: self.system_store.uuid()?,
            my_brokers,
        })
    }

    /// uuid のサブシステムが登録済みならエラー。
    fn check_subsystem_not_registered(&self, uuid: &Uuid) -> JuizResult<()> {
        for subsystem_proxy in self.subsystem_proxies.iter() {
            if uuid == subsystem_proxy.uuid() {
                log::error!(
                    "system_add_subsystem failed. Subsystem(uuid={uuid}) has already added."
                );
                return Err(anyhow!(JuizError::ObjectAlreadyRegisteredError {
                    message: format!(
                        "system_add_subsystem failed. Subsystem(uuid={uuid}) has already added."
                    )
                }));
            }
        }
        Ok(())
    }

    /// サブシステムの追加の仕上げ。相手には問い合わせない。
    fn finish_add_subsystem(&mut self, plan: &AddSubsystemPlan, uuid: Uuid) -> JuizResult<()> {
        // 問い合わせている間に同じサブシステムが登録されていないか確かめ直す
        self.check_subsystem_not_registered(&uuid)?;
        self.worker_mut()
            .store_mut()
            .broker_proxies
            .register(plan.bp.clone())?; // 作った相手方のBrokerProxyを自分に登録しておく
                                         // 同じアドレスのサブシステムが別の UUID で登録済みなら、それは止まって再起動する前の古いものなので外す。
                                         // 残すと一覧などの再帰的な問い合わせで同じサブシステムに 2 回問い合わせてしまう (issue #60)
        let new_bp_id = juiz_borrow(&plan.bp)?.identifier();
        self.subsystem_proxies.retain(|ssp| {
            let same_address = juiz_borrow(&ssp.broker_proxy())
                .map(|b| b.identifier() == new_bp_id)
                .unwrap_or(false);
            if same_address {
                log::info!(
                    "Subsystem(uuid={}) at the same address ({new_bp_id}) is replaced by Subsystem(uuid={uuid}).",
                    ssp.uuid()
                );
            }
            !same_address
        });
        // 最後にサブシステムのProxyを登録しておく。
        self.subsystem_proxies
            .push(SubSystemProxy::new(uuid, plan.bp.clone())?);
        log::info!(
            "In system_add_subsystem({}) successfully exit",
            plan.profile
        );
        Ok(())
    }

    /// マスターシステムの追加の準備。相手には問い合わせない。
    fn prepare_add_mastersystem(&self, profile: Value) -> JuizResult<AddMastersystemPlan> {
        // まずは渡されたプロファイルを確認して、BrokerProxyへの参照を得る。
        let bp = match profile.as_object() {
            Some(prof_obj) => {
                match prof_obj.get("subsystem") {
                    Some(subsystem_value) => {
                        let broker_name = obj_get_str(subsystem_value, "broker_name")?;
                        let broker_type = obj_get_str(subsystem_value, "broker_type")?;
                        let id_str = IdentifierStruct::new_broker(broker_type, broker_name);
                        // 与えられたサブシステムのプロファイルが良好なので、brokerProxyを必要ならば作る関数を呼ぶ。
                        log::debug!("【system_add_mastersystem】profileに従ってBroker(broker_type={broker_type}, broker_name={broker_name}) を作成します。");
                        self.system_store
                            .create_broker_proxy(self.worker(), &id_str.to_broker_manifest())
                    }
                    None => {
                        log::error!(
                            "【system_add_mastersystem】引数profileにsubsystem情報がありません。"
                        );
                        Err(anyhow!(JuizError::InvalidIdentifierError {
                            message: "".to_owned()
                        }))
                    }
                }
            }
            None => {
                // そもそも渡されたValue型の値がobject型ではない。
                log::error!("【system_add_mastersystem】引数profileがobject型ではありません。");
                Err(anyhow!(JuizError::ValueIsNotObjectError {
                    value: profile.clone()
                }))
            }
        }?;
        // 渡されたプロファイルの中にuuidが含まれていたらそれを使う。なければ negotiate で取ってくる。
        let uuid_value = obj_get_obj(&profile, "subsystem")?.get("uuid").cloned();
        Ok(AddMastersystemPlan {
            uuid_value,
            bp,
            my_uuid: self.system_store.uuid()?,
            my_broker_ids: self.broker_list(false)?,
            profile,
        })
    }

    /// マスターシステムの追加の仕上げ。相手には問い合わせない。
    fn finish_add_mastersystem(
        &mut self,
        plan: &AddMastersystemPlan,
        uuid: Uuid,
    ) -> JuizResult<()> {
        self.worker_mut()
            .store_mut()
            .broker_proxies
            .register(plan.bp.clone())?;
        log::info!(
            "mastersystem(uuid={uuid})を登録しました。マスターシステムのproxyを登録します。"
        );
        // 星形につなぐと複数の System がこちらを subsystem にするので、マスターシステムは足していく (issue #478)。
        // 同じ UUID のもの (つなぎ直し) と、同じアドレスに別の UUID で残っているもの (止まって再起動する前の古いもの、
        // issue #60 と同じ) は置き換える
        let new_bp_id = juiz_borrow(&plan.bp)?.identifier();
        self.master_system_proxies.retain(|m| {
            let same = m.uuid() == &uuid
                || juiz_borrow(&m.broker_proxy())
                    .map(|b| b.identifier() == new_bp_id)
                    .unwrap_or(false);
            if same {
                log::info!(
                    "Mastersystem(uuid={}) at {new_bp_id} is replaced by Mastersystem(uuid={uuid}).",
                    m.uuid()
                );
            }
            !same
        });
        self.master_system_proxies
            .push(SubSystemProxy::new(uuid, plan.bp.clone())?);
        Ok(())
    }
}

impl ProcessBrokerProxy for CoreBroker {
    fn process_call_partial(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】process_call_partial({id:}, {args})");
        if id.broker_type_name == "core" {
            let p = self
                .worker()
                .store()
                .processes
                .get(&id.to_string())?
                .clone();
            // 型検査は渡された引数だけ。補う値は p_apply・push のときに検査済み
            self.check_call_types(&p, &args)?;
            let result = p.lock()?.call_partial(args);
            result
        } else {
            self.worker()
                .process_proxy_from_identifier(id, true)?
                .lock()?
                .call_partial(args)
        }
    }

    fn process_call(&self, id: &ProcessIdentifier, args: CapsuleMap) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】process_call({id:}, {args})");
        if id.broker_type_name == "core" {
            let p = self
                .worker()
                .store()
                .processes
                .get(&id.to_string())?
                .clone();
            self.check_call_types(&p, &args)?;
            let result = p.lock()?.call(args);
            result
        } else {
            self.worker()
                .process_proxy_from_identifier(id, true)?
                .lock()?
                .call(args)
        }
    }

    fn process_execute(&self, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】process_execute({id:})");
        //let idstruct = IdentifierStruct::try_from(id.clone())?;
        if id.broker_type_name == "core" {
            self.worker()
                .store()
                .processes
                .get(&id.to_string())?
                .lock()?
                .execute()
        } else {
            self.worker()
                .process_proxy_from_identifier(id, true)?
                .lock()?
                .execute()
        }
    }

    fn process_profile(&self, id: &ProcessIdentifier) -> JuizResult<ProcessProfile> {
        Ok(self
            .worker()
            .store()
            .processes
            .get(&id.to_string())?
            .lock()?
            .profile()?)
    }

    fn process_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ProcessIdentifier>> {
        log::trace!("【呼出】process_list({recursive})");
        let mut ids = self.worker().store().processes_id();
        log::debug!("【process_list】ローカルなStoreにあるProcessは{ids:?}");
        if !recursive {
            return Ok(ids);
        }

        // マスターシステムもたどる。通ってきた System へは戻らない (issue #559)
        for (ssp, next_via) in self.list_walk_targets()?.iter() {
            log::debug!("【process_list】つながった System({ssp:})にあるprocessも調べます。");
            let plist = Self::list_from(ssp, &next_via, "process_list", |bp| {
                let mut ids = bp.process_list(recursive, None)?;
                // つながった System のものは、その System へのブローカーを指す識別子にする
                for id in ids.iter_mut() {
                    id.broker_name = bp.name().to_owned();
                    id.broker_type_name = bp.type_name().to_owned();
                }
                Ok(ids)
            });
            log::debug!("【process_list】Subsystem({ssp:})にあるprocessは{plist:?}");
            ids.extend(plist);
        }
        Ok(ids)
    }

    fn process_push_by(
        &self,
        id: &ProcessIdentifier,
        arg_name: String,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        self.worker()
            .store()
            .processes
            .get(&id.to_string())?
            .lock()?
            .push_by(arg_name.as_str(), value)
    }

    fn process_try_connect_to(
        &mut self,
        connection_manifest_ref: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!(
            "【呼出】process_try_connect_to({})",
            connection_manifest_ref
        );
        let mut connection_manifest = connection_manifest_ref.clone();
        connection_manifest.source_process_id.broker_type_name = "core".to_owned();
        connection_manifest.source_process_id.broker_name = "core".to_owned();
        let destination_process = self
            .worker_mut()
            .any_process_proxy_from_identifier(&connection_manifest.destination_process_id, true)?;
        Ok(self
            .worker_mut()
            .any_process_proxy_from_identifier(&connection_manifest.source_process_id, true)?
            .lock_mut()?
            .try_connect_to(destination_process, &connection_manifest)
            .and_then(|v| {
                log::trace!(
                    "【完了】process_try_connect_to({})",
                    connection_manifest_ref
                );
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【エラー】process_try_connect_to({})。エラーは ({e})",
                    connection_manifest_ref
                );
                Err(e)
            })?
            .into())
    }

    fn process_notify_connected_from(
        &mut self,
        connection_manifest_ref: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("【呼出】process_notify_connected_from({connection_manifest_ref})");
        let connection_manifest = connection_manifest_ref.clone();
        // connection_manifest.destination_process_id.broker_type_name = "core".to_owned();
        // connection_manifest.destination_process_id.broker_name = "core".to_owned();
        let source_process = self.worker_mut().any_process_proxy_from_identifier(&connection_manifest.source_process_id, true).or_else(|e|{
            log::error!("【process_notify_connected_from】any_process_proxy_from_identifier(source={:})が失敗しました。エラー({e})", connection_manifest.source_process_id);
            Err(e)
        })?; //self.store().processes.get(source_process_id)?;
        Ok(self.worker_mut().any_process_proxy_from_identifier(&connection_manifest.destination_process_id, true).or_else(|e|{
            log::error!("【process_notify_connected_from】any_process_proxy_from_identifier(destination={:})が失敗しました。エラー({e})", connection_manifest.destination_process_id);
            Err(e)
        })?
            .lock_mut()?.notify_connected_from(source_process, &connection_manifest).and_then(|v| {
            log::trace!("【完了】process_notify_connected_from({})", connection_manifest_ref);
            Ok(v)
        }).or_else(|e| {
            log::error!("【エラー】process_notify_connected_from({})。エラーは ({e})", connection_manifest_ref);
            Err(e)
        })?.into())
    }

    fn process_p_apply(
        &mut self,
        id: &ProcessIdentifier,
        arg_name: &str,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        let p = self
            .worker()
            .store()
            .processes
            .get(&id.to_string())?
            .clone();
        self.check_p_apply_type(&p, arg_name, &value)?;
        // 読み出しロックで受ける。System をまたぐ apply の輪でも止まらないようにするため
        // (docs/spec/conditional-dataflow.md §3.2)
        let result = p.lock()?.apply_by(arg_name, value)?;
        Ok(result)
    }

    fn process_create(&mut self, manifest: &ProcessManifest) -> JuizResult<ProcessProfile> {
        log::trace!("【呼出】process_create({})", manifest);
        self.worker_mut()
            .create_process_ref(manifest)
            .and_then(|v| {
                log::trace!("【完了】process_create({})", manifest);
                Ok(v)
            })
            .or_else(|e| {
                log::error!("【失敗】process_create({})。エラーは({e})", manifest);
                Err(e)
            })?
            .lock()?
            .profile()
    }

    fn process_destroy(&mut self, identifier: &ProcessIdentifier) -> JuizResult<ProcessProfile> {
        log::trace!("【呼出】process_destroy({})", identifier);
        match self
            .worker_mut()
            .destroy_process_ref(identifier)?
            .lock_mut()
        {
            Ok(mut p) => {
                let prof = p.profile()?;
                p.purge()?;
                log::trace!("【完了】process_destroy({})", identifier);
                Ok(prof)
            }
            Err(_) => todo!(),
        }
    }

    fn process_openapi_spec(&self, identifier: &ProcessIdentifier) -> JuizResult<Value> {
        log::trace!("【呼出】process_openapi_spec({})", identifier);
        self.worker()
            .store()
            .processes
            .get(&identifier.to_string())?
            .lock_mut()?
            .openapi_spec()
            .and_then(|v| {
                log::trace!("【完了】process_openapi_spec({})", identifier);
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【失敗】process_openapi_spec({})。エラーは({e})",
                    identifier
                );
                Err(e)
            })
    }
}

impl ContainerBrokerProxy for CoreBroker {
    fn container_profile(&self, id: &ContainerIdentifier) -> JuizResult<ContainerProfile> {
        let store = self.worker().store();
        let container = store.containers.get(&id.to_string())?;
        let mut profile = store.container_profile(&container)?;
        // 写しを取りに来ている別 System (transformations.md §19.10)
        profile.remote_children = self.transformations().remote_children(&id.to_string())?;
        // 3D モデルのモデル情報。無ければ null (container-model.md §6.1・§7)
        profile.model = store.models.info(&container.identifier().to_string())?;
        Ok(profile)
    }

    fn container_model_info(&self, identifier: &str) -> JuizResult<Value> {
        self.container_model_info_impl(identifier)
    }

    fn container_model(&self, identifier: &str) -> JuizResult<Value> {
        self.container_model_json(identifier)
    }

    fn container_set_model(&self, identifier: &str, model: &Value) -> JuizResult<Value> {
        self.container_set_model_impl(identifier, model)
    }

    fn container_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ContainerIdentifier>> {
        log::trace!(
            "【呼出】container_list({}, caller={:?})",
            recursive,
            _caller_broker_profile
        );
        let mut ids = self
            .worker()
            .store()
            .containers
            .objects()
            .iter()
            .map(|(_k, c)| c.identifier())
            .collect::<Vec<ContainerIdentifier>>();
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                // 副系のものは、副系へのブローカーを指す識別子にする (process_list と同じ。issue #112)
                ids.extend(Self::list_from(ssp, &next_via, "container_list", |p| {
                    let mut ids = p.container_list(recursive, None)?;
                    for id in ids.iter_mut() {
                        id.broker_name = p.name().to_owned();
                        id.broker_type_name = p.type_name().to_owned();
                    }
                    Ok(ids)
                }));
            }
        }
        Ok(ids)
    }

    fn container_create(
        &mut self,
        manifest: &ContainerManifest,
        args: CapsuleMap,
    ) -> JuizResult<ContainerProfile> {
        log::trace!("【呼出】container_create({}, {})", manifest, args);
        // model は conf でだけ書ける (docs/spec/container-model.md §5.5)
        if manifest.model.is_some() || args.get("model").is_ok() {
            crate::models::reject_model_from_api(&jvalue!({"model": true}))?;
        }
        let type_name: String = manifest.type_name.clone(); // manifest.get("type_name")?.try_into()?;
        let name = manifest
            .name
            .clone()
            .or(Some(format!("{}0", type_name)))
            .unwrap();
        // manifest のネームスペースと Anchor の rate も使う (args に無ければ、issue #370)
        let mut args = args;
        if !manifest.namespace.is_empty() && args.get("namespace").is_err() {
            args.insert(
                "namespace".to_owned(),
                jvalue!(manifest.namespace.clone()).into(),
            );
        }
        if let (Some(rate), Err(_)) = (manifest.rate, args.get("rate")) {
            args.insert("rate".to_owned(), jvalue!(rate).into());
        }
        self.worker_mut()
            .create_container_ref(type_name.as_str(), name.as_str(), args)
            .and_then(|v| {
                log::trace!("【完了】container_create({})", manifest);
                Ok(v)
            })
            .or_else(|e| {
                log::error!("【エラー】container_create({})", manifest);
                Err(e)
            })?
            .lock()?
            .profile()
    }

    fn container_destroy(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerProfile> {
        log::trace!("【呼出】container_destroy({})", identifier);
        self.worker_mut()
            .destroy_container_ref(identifier)
            .and_then(|v| {
                log::trace!("【完了】container_destroy({})", identifier);
                Ok(v)
            })
            .or_else(|e| {
                log::error!("【エラー】container_destroy({})", identifier);
                Err(e)
            })
    }
}

impl ContainerProcessBrokerProxy for CoreBroker {
    fn container_process_profile(&self, id: &ProcessIdentifier) -> JuizResult<ProcessProfile> {
        self.worker()
            .store()
            .container_processes
            .get(&id.to_string())?
            .lock()?
            .profile()
    }

    fn container_process_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ProcessIdentifier>> {
        let mut ids = self.worker().store().container_processes_id();
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                // 副系のものは、副系へのブローカーを指す識別子にする (process_list と同じ。issue #112)
                ids.extend(Self::list_from(ssp, &next_via, "container_process_list", |p| {
                    let mut ids = p.container_process_list(recursive, None)?;
                    for id in ids.iter_mut() {
                        id.broker_name = p.name().to_owned();
                        id.broker_type_name = p.type_name().to_owned();
                    }
                    Ok(ids)
                }));
            }
        }
        Ok(ids)
    }

    fn container_process_call(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】container_process_call(id={id:}, {args})");
        if id.broker_type_name == "core" {
            let p = self
                .worker()
                .store()
                .container_processes
                .get(&id.to_string())?
                .clone();
            self.check_call_types(&p, &args)?;
            let result = p.lock()?.call(args);
            result
                .and_then(|v| {
                    log::trace!("【完了】container_process_call(id={id:})");
                    Ok(v)
                })
                .or_else(|e| {
                    log::error!("【エラー】container_process_call(id={id:})。エラーは ({e})");
                    Err(e)
                })
        } else {
            self.worker()
                .process_proxy_from_identifier(id, true)?
                .lock()?
                .call(args)
                .and_then(|v| {
                    log::trace!("【完了】container_process_call(id={id:})");
                    Ok(v)
                })
                .or_else(|e| {
                    log::error!("【エラー】container_process_call(id={id:})。エラーは ({e})");
                    Err(e)
                })
        }
    }

    fn container_process_call_partial(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】container_process_call_partial(id={id:}, {args})");
        if id.broker_type_name == "core" {
            let p = self
                .worker()
                .store()
                .container_processes
                .get(&id.to_string())?
                .clone();
            self.check_call_types(&p, &args)?;
            let result = p.lock()?.call_partial(args);
            result
        } else {
            self.worker()
                .process_proxy_from_identifier(id, true)?
                .lock()?
                .call_partial(args)
        }
    }

    fn container_process_execute(&self, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        if id.broker_type_name == "core" {
            self.worker()
                .store()
                .container_processes
                .get(&id.to_string())?
                .lock()?
                .execute()
                .and_then(|v| {
                    log::trace!("【完了】container_process_execute(id={id:})");
                    Ok(v)
                })
                .or_else(|e| {
                    log::error!("【エラー】container_process_execute(id={id:})。エラーは ({e})");
                    Err(e)
                })
        } else {
            self.worker()
                .process_proxy_from_identifier(id, true)?
                .lock()?
                .execute()
                .and_then(|v| {
                    log::trace!("【完了】container_process_execute(id={id:})");
                    Ok(v)
                })
                .or_else(|e| {
                    log::error!("【エラー】container_process_execute(id={id:})。エラーは ({e})");
                    Err(e)
                })
        }
    }

    fn container_process_create(
        &mut self,
        container_id: &ContainerIdentifier,
        manifest: &ProcessManifest,
    ) -> JuizResult<ProcessProfile> {
        log::trace!(
            "【呼出】container_process_create({}, {})",
            container_id,
            manifest
        );
        let container = self.worker_mut().container_from_identifier(container_id)?;
        self.worker_mut()
            .create_container_process_ref(container, manifest)?
            .lock()?
            .profile()
    }

    fn container_process_destroy(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessProfile> {
        log::trace!("【呼出】container_process_destropy{})", identifier);
        self.worker_mut()
            .destroy_container_process_ref(identifier)
            .and_then(|v| {
                log::trace!("【完了】container_process_destroy({identifier:})");
                Ok(v)
            })
            .or_else(|e| {
                log::error!("【エラー】container_process_destroy({identifier:})。エラーは ({e})");
                Err(e)
            })
    }

    fn container_process_p_apply(
        &mut self,
        id: &ProcessIdentifier,
        arg_name: &str,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        let p = self
            .worker()
            .store()
            .container_processes
            .get(&id.to_string())?
            .clone();
        self.check_p_apply_type(&p, arg_name, &value)?;
        // 読み出しロックで受ける。System をまたぐ apply の輪でも止まらないようにするため
        // (docs/spec/conditional-dataflow.md §3.2)
        let result = p.lock()?.apply_by(arg_name, value)?;
        Ok(result)
    }

    fn container_process_openapi_spec(&self, identifier: &ProcessIdentifier) -> JuizResult<Value> {
        log::trace!("【呼出】container_process_openapi_spec({})", identifier);
        self.worker()
            .store()
            .container_processes
            .get(&identifier.to_string())?
            .lock_mut()?
            .openapi_spec()
            .and_then(|v| {
                log::trace!("【完了】container_process_openapi_spec({})", identifier);
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【失敗】container_process_openapi_spec({})。エラーは({e})",
                    identifier
                );
                Err(e)
            })
    }
}

impl BrokerBrokerProxy for CoreBroker {
    fn broker_list(&self, recursive: bool) -> JuizResult<Vec<String>> {
        log::trace!("【broker_list】ローカルなStoreにあるBrokerを調べます。");
        let mut ids = self.worker().store().brokers_list_ids()?;
        if recursive {
            log::trace!("【broker_list】サブシステムのBrokerも調べます。");
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                ids.extend(Self::list_from(ssp, &next_via, "broker_list", |p| {
                    p.broker_list(recursive)
                }));
            }
        } else {
            log::trace!("【broker_list】サブシステムのBrokerは調べません。");
        }
        log::trace!("【broker_list】Brokerのリストを返します。ids: {ids:?}");
        Ok(ids)
    }

    fn broker_profile(&self, id: &Identifier) -> JuizResult<BrokerProfile> {
        self.worker().store().broker_profile(id)
    }
}

impl TopicBrokerProxy for CoreBroker {
    fn topic_list(&self) -> JuizResult<Vec<TopicIdentifier>> {
        let mut ids = self.worker().store().topics_list_ids()?;
        if true {
            //for (_, proxy ) in self.store().broker_proxies.objects().iter() {
            for ssp in self.subsystem_proxies.iter() {
                let proxy = ssp.broker_proxy();

                let mut plist = juiz_borrow(&proxy)?.topic_list()?;
                ids.append(&mut plist);
            }
        }
        Ok(ids.into())
    }

    fn topic_push(
        &self,
        name: &str,
        capsule: CapsulePtr,
        pushed_system_uuid: Option<Uuid>,
    ) -> JuizResult<()> {
        log::trace!("topic_push(name={name}) called");
        match self.worker().store().topics.get(name) {
            Some(topic) => {
                let r = topic.push(capsule, pushed_system_uuid);
                log::trace!("topic_push(name={name}) exit");
                r
            }
            None => Err(anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: name.to_owned() + ":topic"
            })),
        }
    }

    fn topic_request_subscribe_via(
        &mut self,
        name: &str,
        opt_system_uuid: Option<Uuid>,
        via: &[Uuid],
    ) -> JuizResult<Value> {
        log::trace!("topic_request_subscribe(name={name}, uuid={opt_system_uuid:?}, via={via:?}) called");
        let mut do_subscribe = false;
        for (topic_name, topic) in self.worker().store().topics.iter() {
            if topic_name.as_str() == name {
                if topic.num_local_subscribers()? > 0 {
                    log::trace!("found subscriber of topic(name={name})");
                    do_subscribe = true;
                }
            }
        }
        let my_uuid = Uuid::parse_str(self.system_uuid()?.as_str().unwrap())?;
        // ここでシステムとマスターシステムに問い合わせて、subscribe要求があれば、自身にTopicを追加して、
        // Systemに対するProxyを新しく生成したTopicに登録してデータがリレーされるようにする
        for (ssp, next_via) in self.topic_request_targets(my_uuid, opt_system_uuid, via) {
            let result = juiz_write(&ssp.broker_proxy()).and_then(|mut bp| {
                bp.topic_request_subscribe_via(name, Some(my_uuid), &next_via)
            });
            if !Self::topic_request_answer(result, "subscribe", name, &ssp) {
                continue;
            }
            // システムが購読を希望していたら、自分のlocalにTopicPtrを作り、それと相手システムを接続する
            log::trace!("found subscriber of topic(name={name}) in System({})", ssp.uuid());
            let topic = self.worker_mut().create_topic(name.to_owned())?;
            topic.register_subscriber_subsystem(ssp.clone())?;
            do_subscribe = true;
        }
        Ok(jvalue!({"subscribe": do_subscribe}))
    }

    fn topic_request_publish_via(
        &mut self,
        name: &str,
        opt_system_uuid: Option<Uuid>,
        via: &[Uuid],
    ) -> JuizResult<Value> {
        log::trace!("topic_request_publish(name={name}, uuid={opt_system_uuid:?}, via={via:?}) called");

        let opt_parent_system = if opt_system_uuid.is_some() {
            let uuid = opt_system_uuid.unwrap();
            self.find_subsystem_by_uuid(uuid)
        } else {
            // log::trace!("topic_request_publish was NOT requested by subsystem.");
            None
        };

        //まず、自分がpublisherならばtrueを返す準備。
        let mut do_publish = false;
        for (topic_name, topic) in self.worker().store().topics.iter() {
            if topic_name.as_str() == name {
                if topic.num_local_publishers()? > 0 {
                    // 該当する名前をもつTopicをPublishするものを持っている。
                    do_publish = true;
                    if let Some(parent_system) = opt_parent_system.as_ref() {
                        topic.register_subscriber_subsystem(parent_system.clone())?;
                    }
                }
            }
        }

        // マスターシステムとサブシステムに問い合わせる。publisher として true を返してきたら、
        // 自分の local に TopicPtr を作り、呼び出し元のシステムへデータがリレーされるようにする
        let my_uuid = Uuid::parse_str(self.system_uuid()?.as_str().unwrap())?;
        for (ssp, next_via) in self.topic_request_targets(my_uuid, opt_system_uuid, via) {
            let result = juiz_write(&ssp.broker_proxy()).and_then(|mut bp| {
                bp.topic_request_publish_via(name, Some(my_uuid), &next_via)
            });
            if !Self::topic_request_answer(result, "publish", name, &ssp) {
                continue;
            }
            log::trace!("System({}) publishes topic({})", ssp.uuid(), name);
            let topic = self.worker_mut().create_topic(name.to_owned())?;
            if let Some(parent_system) = opt_parent_system.as_ref() {
                topic.register_subscriber_subsystem(parent_system.clone())?;
            }
            do_publish = true;
        }
        Ok(jvalue!({"publish": do_publish}))
    }
}

impl CoreBroker {
    /// topic/request_subscribe・request_publish を転送する相手 (マスターシステムとサブシステム) と、
    /// 相手に渡す `via` の組。
    ///
    /// 呼び出し元 (`opt_system_uuid`) と、この問い合わせが通ってきた System (`via`) には転送しない。
    /// 通ってきた System は応答を待っていて、そこへ戻すと輪になって止まる (issue #449)。
    /// 呼び出し元が無い (`None`) ときは、これまでどおり転送しない。
    fn topic_request_targets(
        &self,
        my_uuid: Uuid,
        opt_system_uuid: Option<Uuid>,
        via: &[Uuid],
    ) -> Vec<(SubSystemProxy, Vec<Uuid>)> {
        let Some(caller) = opt_system_uuid else {
            return Vec::new();
        };
        if via.contains(&my_uuid) {
            // 自分を通ってきた問い合わせが戻ってきた。転送すると自分の応答待ちに当たる
            log::debug!("topic request came back to this System(uuid={my_uuid}) through {via:?}. Not forwarded.");
            return Vec::new();
        }
        let mut next_via: Vec<Uuid> = via.to_vec();
        for u in [caller, my_uuid] {
            if !next_via.contains(&u) {
                next_via.push(u);
            }
        }
        let mut targets: Vec<(SubSystemProxy, Vec<Uuid>)> = Vec::new();
        for ssp in self.connected_systems() {
            if next_via.contains(ssp.uuid()) {
                continue;
            }
            if targets.iter().any(|(t, _)| t.uuid() == ssp.uuid()) {
                continue;
            }
            targets.push((ssp.clone(), next_via.clone()));
        }
        targets
    }

    /// 転送した問い合わせの答え。失敗しても (相手が止まっている・応答待ちで時間切れなど) 自分の問い合わせは
    /// 続ける (issue #449)。失敗は false として扱い、警告だけ出す
    fn topic_request_answer(
        result: JuizResult<Value>,
        key: &str,
        name: &str,
        ssp: &SubSystemProxy,
    ) -> bool {
        match result.and_then(|v| obj_get_bool(&v, key)) {
            Ok(b) => b,
            Err(e) => {
                log::warn!(
                    "topic/request_{key}(name={name}) to System(uuid={}) failed. The topic is not relayed through it. {e:#}",
                    ssp.uuid()
                );
                false
            }
        }
    }
}

impl ExecutionContextBrokerProxy for CoreBroker {
    fn ec_list(&self, recursive: bool) -> JuizResult<Value> {
        //Ok(self.store().ecs.list_ids()?.into())

        let mut ids = self.worker().store().ecs.list_ids()?;
        let ids_arr = ids.as_array_mut().unwrap();
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                ids_arr.extend(Self::list_from(ssp, &next_via, "ec_list", |p| {
                    Ok(get_array(&p.ec_list(recursive)?)?.clone())
                }));
            }
        }
        Ok(ids)
    }

    fn ec_profile(&self, id: &Identifier) -> JuizResult<Value> {
        juiz_lock(&self.worker().store().ecs.get(id)?)
            .with_context(|| {
                format!("locking ec(id={id:}) in CoreBroker::ec_profile() function")
            })?
            .profile_full()
    }

    fn ec_get_state(&self, id: &Identifier) -> JuizResult<Value> {
        Ok(jvalue!(juiz_lock(&self.worker().store().ecs.get(id)?)
            .with_context(|| format!(
                "locking ec(id={id:}) in CoreBroker::ec_get_state() function"
            ))?
            .get_state()?
            .to_string())
        .into())
    }

    fn ec_start(&mut self, id: &Identifier) -> JuizResult<Value> {
        Ok(juiz_lock(&self.worker().store().ecs.get(id)?)
            .with_context(|| {
                format!("locking ec(id={id:}) in CoreBroker::ec_get_state() function")
            })?
            .start()?
            .into())
    }

    fn ec_stop(&mut self, id: &Identifier) -> JuizResult<Value> {
        Ok(juiz_lock(&self.worker().store().ecs.get(id)?)
            .with_context(|| {
                format!("locking ec(id={id:}) in CoreBroker::ec_get_state() function")
            })?
            .stop()?
            .into())
    }

    fn ec_create(&mut self, manifest: &Value) -> JuizResult<Value> {
        let ec = self.worker_mut().create_ec_ref(manifest.clone())?;
        juiz_lock(&ec.clone())?.profile_full()
    }

    fn ec_destroy(&mut self, identifier: &Identifier) -> JuizResult<Value> {
        log::trace!("【呼出】ec_destroy({identifier})");
        let ec = self.worker().store().ecs.get(identifier)?;
        let profile = {
            let mut ec = juiz_lock(&ec).with_context(|| {
                format!("locking ec(id={identifier:}) in CoreBroker::ec_destroy() function")
            })?;
            ec.stop()?;
            ec.profile_full()?
        };
        self.worker_mut()
            .store_mut()
            .ecs
            .deregister_by_id(identifier)?;
        Ok(profile)
    }
}

impl ConnectionBrokerProxy for CoreBroker {
    fn connection_list(&self, recursive: bool) -> JuizResult<Vec<ConnectionIdentifier>> {
        log::trace!("connection_list(recursive={recursive}) called");
        let cons = self.worker().connection_profile_list()?;
        let mut ids_arr: Vec<ConnectionIdentifier> = cons
            .into_iter()
            .map(|con_prof| -> ConnectionIdentifier {
                Into::<ConnectionIdentifier>::into(con_prof)
            })
            .collect();
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                ids_arr.extend(Self::list_from(ssp, &next_via, "connection_list", |p| {
                    p.connection_list(recursive)
                }));
            }
        }
        Ok(ids_arr)
    }

    fn connection_profile(&self, id: &ConnectionIdentifier) -> JuizResult<ConnectionProfile> {
        self.worker().connection_profile(id, true)
    }

    fn connection_create(
        &mut self,
        manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("CoreBroker::connection_create({manifest}) called");
        self.worker_mut().create_connection(manifest)
    }

    fn connection_destroy(&mut self, id: &ConnectionIdentifier) -> JuizResult<ConnectionProfile> {
        self.worker_mut().destroy_connection(id)
    }
}

// fn check_if_both_side_is_on_same_host(source_id: Identifier, destination_id: Identifier) -> JuizResult<(Identifier, Identifier)> {
//     log::trace!("check_if_both_side_is_on_same_host({source_id}, {destination_id}) called");
//     let mut source_id_struct = IdentifierStruct::try_from(source_id)?;
//     let mut destination_id_struct = IdentifierStruct::try_from(destination_id)?;
//     if (source_id_struct.broker_name == destination_id_struct.broker_name) &&
//         (source_id_struct.broker_type_name == destination_id_struct.broker_type_name) {
//         source_id_struct.broker_name = "core".to_owned();
//         source_id_struct.broker_type_name = "core".to_owned();
//         destination_id_struct.broker_name = "core".to_owned();
//         destination_id_struct.broker_type_name = "core".to_owned();
//     }
//     Ok((source_id_struct.to_identifier(), destination_id_struct.to_identifier()))
// }

// fn check_connection_source_destination(manifest: &Value) -> JuizResult<(Identifier, Identifier)> {
//     let source = obj_get(manifest, "source")?;
//     let destination = obj_get(manifest, "destination")?;

//     let source_id_result = obj_get_str(source, "identifier");
//     let destination_id_result = obj_get_str(destination, "identifier");

//     // まずIDが両方ともあったら、brokerが同じものを指していたらcore/coreに直して接続する
//     if source_id_result.is_ok() && destination_id_result.is_ok() {
//         return check_if_both_side_is_on_same_host(source_id_result.unwrap().to_owned(), destination_id_result.unwrap().to_owned());
//     }

//     // IDがない場合はProcessかContainerProcessかが曖昧だが一旦Processで
//     return Ok((id_from_manifest(source)?, id_from_manifest(destination)?))
// }

impl CompositeBrokerProxy for CoreBroker {
    fn composite_create(&mut self, manifest: &CompositeManifest) -> JuizResult<ProcessManifest> {
        log::trace!("【呼出】composite_create(type_name={})", manifest.type_name);
        self.worker_mut()
            .register_composite_any(manifest)
            .or_else(|e| {
                log::error!(
                    "【エラー】composite_create(type_name={})。エラーは ({e})",
                    manifest.type_name
                );
                Err(e)
            })
    }

    fn composite_list(&self) -> JuizResult<Vec<String>> {
        self.worker().composite_type_names()
    }

    fn composite_profile(&self, type_name: &str) -> JuizResult<ProcessManifest> {
        self.worker().composite_manifest(type_name)
    }

    fn composite_destroy(&mut self, type_name: &str) -> JuizResult<ProcessManifest> {
        log::trace!("【呼出】composite_destroy(type_name={type_name})");
        self.worker_mut()
            .deregister_composite(type_name)
            .or_else(|e| {
                log::error!("【エラー】composite_destroy(type_name={type_name})。エラーは ({e})");
                Err(e)
            })
    }

    fn composite_container_create(&mut self, manifest: &Value) -> JuizResult<ContainerProfile> {
        log::trace!("【呼出】composite_container_create({manifest})");
        let container =
            crate::core::create_composite_container_from_value(self.worker_mut(), manifest)
                .or_else(|e| {
                    log::error!("【エラー】composite_container_create({manifest})。エラーは ({e})");
                    Err(e)
                })?;
        self.worker().store().container_profile(&container)
    }
}

impl TypeBrokerProxy for CoreBroker {
    fn type_list(&self) -> JuizResult<Vec<crate::types::TypeEntry>> {
        Ok(self.worker().type_registry()?.list())
    }

    fn type_schema(&self, identifier: &str) -> JuizResult<juiz_sdk::types::TypeSchema> {
        self.worker().type_registry()?.schema(identifier)
    }
}

/// Transformations の API (issue #370)。名前は根のネームスペースから解決する
impl TransformationsBrokerProxy for CoreBroker {
    fn container_pose_from_system(
        &self,
        identifier: &str,
        reference: &str,
        reference_system: Option<&str>,
    ) -> JuizResult<PoseStamped> {
        self.pose_across(identifier, reference, reference_system)
    }

    fn container_pose_state(
        &self,
        query: &crate::transformations::api_types::PoseStateQuery,
    ) -> JuizResult<Value> {
        self.transformations().pose_state(query, "")
    }

    fn container_set_pose_from_system(
        &self,
        identifier: &str,
        reference: &str,
        reference_system: Option<&str>,
        pose: &Pose,
    ) -> JuizResult<PoseStamped> {
        log::trace!("【呼出】container_set_pose({identifier}, {reference}, {reference_system:?}, {pose:?})");
        self.set_pose_across(identifier, reference, reference_system, pose)
    }

    fn transform_list(&self) -> JuizResult<Vec<String>> {
        self.transformations().transform_list()
    }

    fn transform_profile_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
    ) -> JuizResult<Value> {
        self.with_transform(
            identifier,
            source_system,
            |t, id| t.transform_profile(id),
            |bp, id, uuid| bp.transform_profile_from_system(id, Some(uuid)),
        )
    }

    fn transform_create(&self, manifest: &TransformManifest) -> JuizResult<Value> {
        log::trace!("【呼出】transform_create({manifest:?})");
        self.transform_create_in(manifest, "")
    }

    fn transform_update_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
        translation: Option<Vector3>,
        rotation: Option<Quaternion>,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】transform_update({identifier}, {source_system:?}, {translation:?}, {rotation:?})");
        self.with_transform(
            identifier,
            source_system,
            |t, id| t.update_transform(id, translation, rotation),
            |bp, id, uuid| bp.transform_update_from_system(id, Some(uuid), translation, rotation),
        )
    }

    fn transform_destroy_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】transform_destroy({identifier}, {source_system:?})");
        self.with_transform(
            identifier,
            source_system,
            |t, id| t.destroy_transform(id),
            |bp, id, uuid| bp.transform_destroy_from_system(id, Some(uuid)),
        )
    }

    fn anchor_list(&self) -> JuizResult<Vec<String>> {
        self.transformations().anchor_list()
    }

    fn anchor_update(&self, identifier: &str) -> JuizResult<Value> {
        self.transformations().update_anchor(identifier, "")
    }

    fn transformations_tree(&self, anchor: &str) -> JuizResult<Value> {
        // 別 System の Anchor なら、その System に回す (§19.15、issue #567)
        self.tree_across(anchor)
    }

    fn pose_listener_list(&self) -> JuizResult<Vec<String>> {
        self.transformations().pose_listener_list()
    }

    fn pose_listener_profile(&self, identifier: &str) -> JuizResult<Value> {
        self.transformations().pose_listener_profile(identifier)
    }

    fn pose_listener_create(&mut self, manifest: &PoseListenerManifest) -> JuizResult<Value> {
        log::trace!("【呼出】pose_listener_create({manifest:?})");
        self.worker_mut().create_pose_listener(manifest.clone(), "")
    }

    fn pose_listener_destroy(&self, identifier: &str) -> JuizResult<Value> {
        log::trace!("【呼出】pose_listener_destroy({identifier})");
        self.transformations().destroy_pose_listener(identifier)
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
