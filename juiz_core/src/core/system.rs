use home::home_dir;
use juiz_sdk::anyhow::{self, anyhow, Context};
use juiz_sdk::manifests::ContainerIdentifier;
use juiz_sdk::process_identifier::ProcessIdentifier;
use juiz_sdk::utils::manifest_util::manifest_merge;
use juiz_sdk::utils::yaml_conf_load::yaml_conf_load_with;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, RwLock,
};
use std::time::{self, Duration};

use crate::brokers::broker_ptr::BrokerPtr;
use crate::brokers::walk;
use crate::plugin::replace_target_in_plugin_paths;
use crate::prelude::*;

use crate::brokers::broker_factories_wrapper::BrokerFactoriesWrapper;
use crate::brokers::builtin_broker_factories::broker_factory_not_found;

use super::system_builder;
use super::system_store::{SystemStore, SystemStorePtr};

type SpinCallbackFunctionType = dyn Fn() -> JuizResult<()>;

/// [`System::wait_for_signal`] が待つ、止める合図。端末を閉じたときの SIGHUP も止める合図にする
/// (.juizapp をダブルクリックで開いた端末の窓を閉じたとき、docs/spec/app-package.md §17.4、#396)。
#[cfg(not(windows))]
const STOP_SIGNALS: &[i32] = &[
    signal_hook::consts::SIGINT,
    signal_hook::consts::SIGTERM,
    signal_hook::consts::SIGHUP,
];
/// [`System::wait_for_signal`] が待つ、止める合図。Windows では Ctrl+Break の SIGBREAK も待つ (issue #307)。
#[cfg(windows)]
const STOP_SIGNALS: &[i32] = &[
    signal_hook::consts::SIGINT,
    signal_hook::consts::SIGTERM,
    signal_hook::consts::SIGBREAK,
];

/// conf の `subsystems` の各要素について、[`System::setup`] がブローカーを立てる前に呼ぶ確認。
/// 引数は System とその subsystem の conf。エラーを返すと、ブローカーを立てずに setup がそのエラーで失敗する
/// (docs/spec/app-package.md §10.2)
pub type SubsystemCheckFunctionType = dyn Fn(&System, &Value) -> JuizResult<()>;

#[allow(dead_code)]
pub struct System {
    core: ObjectCore,
    core_broker: CoreBrokerPtr,
    store: SystemStorePtr,
    sleep_time: Duration,
    pub tokio_runtime: tokio::runtime::Runtime,
    spin_callback: Option<Box<SpinCallbackFunctionType>>,
    working_dir: Option<PathBuf>,
    subsystem_check: Option<Box<SubsystemCheckFunctionType>>,
    /// この機械の名前の登録 (docs/spec/naming.md §5)。drop で登録ファイルを消す
    naming: Option<crate::naming::Registered>,
    /// LAN への広告 (docs/spec/naming.md §11)。drop で goodbye を送る
    advertisement: Option<crate::naming::lan::Advertisement>,
    /// 名前の登録・広告を済ませたか (登録しないときも 2 回目からは何もしない)
    naming_started: bool,
    /// 登録のときに同じ名前の相手の死活を確かめる方法と、つなげる種類 (§6)
    naming_probe: (Arc<dyn crate::naming::ProfileProbe>, Vec<String>),
}

fn check_system_manifest(manifest: Value) -> JuizResult<Value> {
    if !manifest.is_object() {
        return Err(
            anyhow::Error::from(JuizError::ValueIsNotObjectError { value: manifest })
                .context("check_system_manifest failed."),
        );
    }
    return Ok(manifest);
}

impl JuizObjectCoreHolder for System {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for System {
    fn profile_full(&self) -> JuizResult<Value> {
        let bf: Value = self.core_broker().lock()?.profile_full()?.try_into()?;
        let p = self.core.profile_full()?;
        Ok(obj_merge(
            p,
            &jvalue!({
                "core_broker": bf,
            }),
        )?
        .into())
    }
}

impl System {
    pub fn new(manifest: Value) -> JuizResult<System> {
        log::trace!("【呼出】System::new({manifest})");
        let checked_manifest = check_system_manifest(manifest)?;
        let updated_manifest: Value = merge_home_manifest(checked_manifest)?;
        // plugins の path の {target} は相対パスの解決より前に置き換える (#284)
        let updated_manifest = replace_target_in_plugin_paths(updated_manifest);
        let store = SystemStorePtr::new(SystemStore::new());
        Ok(System {
            core: ObjectCore::create(JuizObjectClass::System("System"), "system", "system"),
            //manifest: updated_manifest.clone(),
            core_broker: CoreBrokerPtr::new(CoreBroker::new(updated_manifest, store.clone())?),
            sleep_time: time::Duration::from_millis(100),
            store,
            tokio_runtime: tokio::runtime::Builder::new_multi_thread()
                .thread_name("juiz_core::System")
                .worker_threads(4)
                .enable_all()
                .build()
                .unwrap(),
            spin_callback: None,
            working_dir: None,
            subsystem_check: None,
            naming: None,
            advertisement: None,
            naming_started: false,
            naming_probe: (
                Arc::new(crate::naming::CoreProbe),
                crate::naming::core_kinds(),
            ),
        })
    }

    pub fn set_spin_callback(&mut self, cb: Box<SpinCallbackFunctionType>) -> () {
        self.spin_callback = Some(cb);
    }

    pub fn set_spin_sleeptime(&mut self, duration: Duration) -> () {
        self.sleep_time = duration;
    }

    pub fn core_broker(&self) -> &CoreBrokerPtr {
        &self.core_broker
    }

    pub fn set_working_dir(mut self, path: &Path) -> Self {
        self.working_dir = Some(path.into());
        self
    }

    /// conf の `subsystems` につなぐ前の確認を決める ([`SubsystemCheckFunctionType`])
    pub fn set_subsystem_check(mut self, check: Box<SubsystemCheckFunctionType>) -> Self {
        self.subsystem_check = Some(check);
        self
    }

    /// 名前の登録のときに、同じ名前の相手の死活を確かめる方法とつなげる種類を決める
    /// (docs/spec/naming.md §6。juiz コマンドは qmp なども確かめられるようにする)
    pub fn set_naming_probe(
        mut self,
        probe: Box<dyn crate::naming::ProfileProbe>,
        kinds: Vec<String>,
    ) -> Self {
        let probe: Arc<dyn crate::naming::ProfileProbe> = Arc::from(probe);
        // 名前で指したつなぎ先 (`name://…`) を引くときも同じ方法を使う (docs/spec/naming.md §9.1)
        match self.core_broker.lock_mut() {
            Ok(mut cb) => cb
                .worker_mut()
                .set_naming_probe(probe.clone(), kinds.clone()),
            Err(e) => log::error!("setting the naming probe failed: {e}"),
        }
        self.naming_probe = (probe, kinds);
        self
    }

    /// この System の名前の登録 (登録していなければ None)
    pub fn naming_registration(&self) -> Option<&crate::naming::Registration> {
        self.naming.as_ref().map(|r| &r.registration)
    }

    /// LAN に広告していれば、その DNS-SD の名前 (docs/spec/naming.md §11)
    pub fn lan_advertisement(&self) -> Option<&str> {
        self.advertisement.as_ref().map(|a| a.fullname())
    }

    /// 動き続ける System を、この機械の名前の一覧に登録する (docs/spec/naming.md §5.1)。
    /// `option.naming.advertise: true` なら LAN にも広告する (§11)。
    /// 登録済みなら何もしない。`option.naming.unique: true` で同じ名前があればエラー
    pub fn register_name(&mut self) -> JuizResult<()> {
        if self.naming_started {
            return Ok(());
        }
        self.naming_started = true;
        let (manifest, brokers) = {
            let cb = self.core_broker().lock()?;
            let manifest = cb.worker().manifest();
            let profiles = cb.worker().store().brokers_profile_full()?;
            let pairs: Vec<(String, String)> = profiles
                .iter()
                .map(|p| (p.type_name.clone(), p.name.clone()))
                .collect();
            let brokers = crate::naming::brokers_from_profiles(
                pairs.iter().map(|(t, n)| (t.as_str(), n.as_str())),
            );
            (manifest, brokers)
        };
        let uuid = self.store.uuid()?.to_string();
        let (probe, kinds) = &self.naming_probe;
        self.naming = crate::naming::register_system(
            &manifest,
            &uuid,
            brokers.clone(),
            probe.as_ref(),
            kinds,
        )?;
        self.advertisement = crate::naming::advertise_system(
            &manifest,
            &uuid,
            brokers,
            self.naming.as_ref().map(|r| &r.registration),
        );
        Ok(())
    }

    /// 名前の登録を消す (docs/spec/naming.md §5.2)
    fn unregister_name(&mut self) {
        // LAN の広告を先に止める (goodbye、§11)
        self.advertisement = None;
        if let Some(r) = self.naming.take() {
            r.unregister();
        }
    }

    pub(crate) fn subsystem_check(&self) -> Option<&SubsystemCheckFunctionType> {
        self.subsystem_check.as_deref()
    }

    pub fn get_working_dir(&self) -> Option<PathBuf> {
        self.working_dir.clone()
    }

    // pub fn any_process_from_typename_and_name(&self, type_name: &str, name: &str) -> JuizResult<ProcessPtr> {
    //     let result = self.process_from_typename_and_name(type_name, name);
    //     if result.is_ok() {
    //         return result;
    //     }
    //     self.container_process_from_typename_and_name(type_name, name)
    // }

    // pub fn process_proxy(&self, id: &Identifier) -> JuizResult<ProcessPtr> {
    //     self.core_broker.lock_mut()?.process_proxy_from_identifier(id)
    // }

    // pub fn container_process_proxy(&self, id: &Identifier) -> JuizResult<ProcessPtr> {
    //     self.core_broker.lock_mut()?.container_process_proxy_from_identifier(id)
    // }

    // pub fn ec_proxy(&self, id: &Identifier) -> JuizResult<Arc<Mutex<dyn ExecutionContextFunction>>> {
    //     self.core_broker.lock_mut()?.ec_proxy_from_identifier(id)
    // }

    pub fn setup(mut self) -> JuizResult<Self> {
        log::trace!("【呼出】System::setup()");
        let manifest_copied = self.core_broker().lock()?.worker().manifest();
        log::debug!("システムのセットアップを開始します。 {:}", manifest_copied);
        // OTel はブローカーやプラグインより先に始める (docs/spec/telemetry.md §4.6)
        let uuid = self.store.uuid()?.to_string();
        if let Some(settings) = crate::telemetry::init(&manifest_copied, &uuid)? {
            // 決めた値を system/profile の option.telemetry に出す (§4.1)
            let mut cb = self.core_broker().lock_mut()?;
            if let Some(opt) = cb.worker_mut().get_opt_mut().as_object_mut() {
                opt.insert("telemetry".to_owned(), settings.to_profile());
            }
        }
        let option = self.get_opt();
        //log::info!("option: {option:}");
        let _ = when_contains_do_mut(&manifest_copied, "plugins", |v| {
            system_builder::setup_plugins(&mut self, v, &option)
                .context("system_builder::setup_plugins in System::setup() failed")
        })?;

        system_builder::setup_objects(&mut self, &manifest_copied)
            .context("setup_objects() failed in setup in system.rs")?;

        system_builder::setup_topic_synchronization(&mut self)?;

        system_builder::setup_ec_activation(&mut self)?;
        system_builder::start_transformations(&self)?;
        log::debug!("システムのセットアップに成功しました。");
        Ok(self)
    }

    fn cleanup(&mut self) -> JuizResult<()> {
        // spin の関数は EC (main_loop_ec など) が置いたもので、EC がプラグインならその中のコードを指す。
        // プラグインを閉じた後に System と一緒に drop すると落ちるので、先に捨てる (#323)
        self.spin_callback = None;
        system_builder::cleanup_objects(self)
    }

    pub fn add_systemproxy_by_id(self, id_opt: Option<Identifier>) -> JuizResult<Self> {
        log::trace!("【呼出】add_systemproxy_by_id(id={id_opt:?})");
        if id_opt.is_none() {
            return Ok(self);
        }
        let id = id_opt.unwrap();
        let id_struct = IdentifierStruct::new_broker_id(id.clone())?;
        let _profile = id_struct.to_broker_manifest();
        let broker_type_name = id_struct.broker_type_name;
        let broker_name = id_struct.broker_name;
        let create_when_not_found = true;
        match self
            .core_broker()
            .lock_mut()
            .unwrap()
            .worker_mut()
            .broker_proxy(
                broker_type_name.as_str(),
                broker_name.as_str(),
                create_when_not_found,
            ) {
            Ok(_) => {}
            Err(e) => {
                log::error!("Error in add_systemproxy_by_id(id={id:?}). Error({e:})");
                return Err(anyhow!(e));
            }
        }
        Ok(self)
    }

    pub fn add_subsystem_by_id(self, id_opt: Option<Identifier>) -> JuizResult<Self> {
        log::trace!("【呼出】add_subsystem_by_id(id={id_opt:?})");
        if id_opt.is_none() {
            return Ok(self);
        }
        let id = id_opt.unwrap();
        let id_struct = IdentifierStruct::new_broker_id(id.clone())?;
        let profile = id_struct.to_broker_manifest();
        match self.core_broker().system_add_subsystem(profile) {
            Ok(_) => {}
            Err(e) => {
                log::error!("Error in add_subsystem_by_id(id={id:?}). Error({e:})");
                return Err(anyhow!(e));
            }
        }
        Ok(self)
    }

    pub fn start_brokers(&mut self) -> JuizResult<()> {
        log::trace!("【呼出】start_brokers()");
        match self.store.lock_mut() {
            Ok(store) => {
                let profs = store
                    .brokers
                    .iter()
                    .map(|(type_name, broker)| {
                        log::debug!("ブローカ({type_name:})を開始します。");
                        //store.register_broker(broker.clone());
                        let p = match broker.lock_mut() {
                            Ok(mut b) => {
                                b.start()?;
                                b.wait_until_started(Duration::from_secs_f64(3.0))?;
                                log::info!("ブローカー({type_name:?})が開始されました。");
                                Ok((b.profile(), broker.clone()))
                            }
                            Err(e) => {
                                log::error!("Broker({type_name:}) lock failed. Error({e:?})");
                                Err(anyhow!(JuizError::ObjectLockError {
                                    target: format!("Broker({type_name})")
                                }))
                            }
                        }?;
                        Ok(p)
                    })
                    .collect::<JuizResult<Vec<(BrokerProfile, BrokerPtr)>>>()?;
                profs.into_iter().for_each(|(v, _b)| {
                    let type_name = v.type_name.clone();
                    let _ = self
                        .core_broker()
                        .lock_mut()
                        .unwrap()
                        .worker_mut()
                        .store_mut()
                        .register_broker_manifest(v)
                        .or_else(|e| {
                            log::error!(
                                "【エラー】Store::register_broker({type_name})失敗。エラー({e:?})"
                            );
                            Err(e)
                        });
                });
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    pub fn wait_brokers_started(&self) -> JuizResult<()> {
        log::trace!("【呼出】wait_brokers_started()");
        // std::thread::sleep(Duration::from_secs_f64(3.0));
        Ok(())
    }

    fn get_opt(&self) -> Value {
        let manif_copied = self.core_broker().lock().unwrap().worker().manifest();
        let manif_obj = manif_copied.as_object().unwrap();
        if manif_obj.contains_key("option") {
            manif_obj.get("option").unwrap().clone()
        } else {
            jvalue!({})
        }
    }

    pub fn start_http_broker(self, flag_start: bool) -> Self {
        log::trace!("【呼出】start_http_brokers(flag_start={flag_start})");
        match self.core_broker().lock_mut() {
            Ok(mut cb) => {
                let opt_value = cb.worker_mut().get_opt_mut().as_object_mut().unwrap();
                if opt_value.contains_key("http_broker") {
                    opt_value
                        .get_mut("http_broker")
                        .unwrap()
                        .as_object_mut()
                        .unwrap()
                        .insert("start".to_owned(), jvalue!(flag_start));
                } else {
                    opt_value.insert("http_broker".to_owned(), jvalue!({"start": flag_start}));
                };
            }
            Err(_) => {
                panic!()
            }
        };
        self
    }

    pub fn cleanup_brokers(&mut self) -> JuizResult<()> {
        log::trace!("【呼出】System::cleanup_brokers()");
        self.store.lock_mut()?.brokers.clear();
        log::trace!("ブローカ生成");
        self.store.lock_mut()?.broker_factories.clear();
        log::trace!("ブローカファクトリー生成");

        log::trace!("【完了】System::cleanup_brokers()");
        Ok(())
    }

    ///
    /// 止める合図(SIGINT・SIGTERM、Windows ではこれに加えて Ctrl+Break の SIGBREAK、ほかの OS では SIGHUP)を待つ。
    /// 待つ間はsleep_time秒だけsleepするたびにself.spin()を呼ぶ。
    ///
    /// SIGBREAK を受けないと、Windows の Ctrl+Break(`CREATE_NEW_PROCESS_GROUP` で起動した
    /// 子プロセスを止めるときにも使われる)で OS の既定の処理が動き、後始末をせずに
    /// 0xC000013A で終わってしまう (issue #307)。
    ///
    pub fn wait_for_signal(&mut self) -> JuizResult<()> {
        // 動き続ける System だけが名前を登録する (docs/spec/naming.md §5.1)
        self.register_name()?;
        let term = Arc::new(AtomicBool::new(false));
        for sig in STOP_SIGNALS {
            let _ = signal_hook::flag::register(*sig, Arc::clone(&term));
        }
        #[cfg(windows)]
        console_close::install();
        while !term.load(Ordering::Relaxed) && !console_close::requested() {
            self.spin();
            std::thread::sleep(self.sleep_time);
        }
        Ok(())
    }

    /// [`System::wait_for_signal`] の綴りを誤った古い名前。
    #[deprecated(since = "0.0.30", note = "wait_for_signal を使ってください")]
    pub fn wait_for_singal(&mut self) -> JuizResult<()> {
        self.wait_for_signal()
    }

    fn stop(&mut self) -> JuizResult<()> {
        // ほかの System とつないでいたら、止まる前に相手から自分の登録を外してもらう (issue #303)
        self.core_broker().leave_connected_systems()?;
        // 止まりかけの System が引かれないよう、ブローカーより先に名前の登録を消す (docs/spec/naming.md §5.2)
        self.unregister_name();
        for (type_name, broker) in self.store.lock()?.brokers.iter() {
            log::info!("ブローカ({type_name:})を停止します。");
            let _ = broker.lock_mut()?.stop()?;
        }
        // ブローカーを止めた後に、送り残しの span を flush して閉じる (docs/spec/telemetry.md §4.6)。
        // Python の Process の中の span (opentelemetry-python) も送らせる (§6.7、#718)
        crate::plugin::flush_python_telemetry();
        crate::telemetry::shutdown();
        Ok(())
    }

    ///
    /// run中およびrun_and_do中に呼ばれる周期実行関数。
    /// set_spin_callback で設定した関数 (main_loop_ec が使う) を 1 回呼ぶ。
    ///
    pub fn spin(&mut self) -> () {
        // log::debug!("System::spin() called");
        if self.spin_callback.is_some() {
            // spin の関数は main_loop_ec が置いたもの。EC の下の Process の span は EC の周期の span の中だけで作る (telemetry.md §6.5)
            let _ec = crate::telemetry::ec_scope();
            let _ = self.spin_callback.as_ref().unwrap()();
        }
    }

    pub fn run(&mut self) -> JuizResult<()> {
        log::trace!("【呼出】System::run()");
        log::info!("【run】Juizシステム({})開始しました。", self.store.uuid()?);
        if let Err(e) = self.register_name() {
            self.stop()?;
            self.cleanup()?;
            return Err(e);
        }
        // self.setup().context("System::setup() in System::run() failed.")?;
        self.wait_for_signal()
            .context("System::wait_for_signal() in System::run() failed.")?;
        self.stop()?;
        log::debug!("【終了】System::run()");
        self.cleanup()?;
        Ok(())
    }

    pub fn run_and_do(
        &mut self,
        func: impl FnOnce(&mut System) -> JuizResult<()>,
    ) -> JuizResult<()> {
        log::trace!("【呼出】System::run_and_do()");
        // self.setup().context("System::setup() in System::run_and_do() failed.")?;
        log::info!(
            "【run_and_do】Juizシステム({})スタートしました。",
            self.store.uuid()?
        );
        if let Err(e) = self.register_name() {
            self.stop()?;
            self.cleanup()?;
            return Err(e);
        }
        (func)(self).context("User function passed for System::run_and_do() failed.")?;
        self.wait_for_signal()
            .context("System::wait_for_signal() in System::run_and_do() failed.")?;
        log::debug!("【終了】System::run_and_do()");
        self.stop()?;
        self.cleanup()?;
        Ok(())
    }

    pub fn run_and_do_once(
        &mut self,
        func: impl FnOnce(&mut System) -> JuizResult<()>,
    ) -> JuizResult<()> {
        log::trace!("【呼出】System::run_and_do_once()");
        // self.setup().context("System::setup() in System::run_and_do_once() failed.")?;
        log::info!(
            "【run_and_do_once】Juizシステム({})スタートしました。",
            self.store.uuid()?
        );
        (func)(self).context("User function passed for System::run_and_do_once() failed.")?;
        //self.wait_for_signal().context("System::wait_for_signal() in System::run_and_do() failed.")?;
        self.stop()?;
        log::debug!("【終了】System::run_and_do_once()");
        self.cleanup()?;
        Ok(())
    }

    // pub fn broker_proxy(&self, manifest: &Value, create_when_not_found: bool) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
    //     log::trace!("System::broker_proxy({}) called", manifest);
    //     self.core_broker.lock_mut()?.broker_proxy_from_manifest(manifest, create_when_not_found)
    // }

    /// type_name のブローカーのファクトリが登録済みか
    pub fn has_broker_factory(&self, type_name: &str) -> JuizResult<bool> {
        Ok(self.store.lock()?.broker_factories.contains_key(type_name))
    }

    pub fn register_broker_factories_wrapper(
        &mut self,
        bf: Arc<Mutex<BrokerFactoriesWrapper>>,
    ) -> JuizResult<Arc<Mutex<BrokerFactoriesWrapper>>> {
        // log::trace!("【呼出】System::egister_broker_factories_wrapper()");
        let type_name = juiz_lock(&bf)?.type_name().to_string();
        log::trace!("【呼出】System::register_broker_factories_wrapper(BrokerFactory(type_name={:?})) called", type_name);
        if self.store.lock()?.broker_factories.contains_key(&type_name) {
            log::error!("system already contains broker factory with type_name='{type_name:}'.");
            return Err(anyhow::Error::from(
                JuizError::BrokerFactoryOfSameTypeNameAlreadyExistsError {
                    type_name: type_name,
                },
            ));
        }
        self.store
            .lock_mut()?
            .broker_factories
            .insert(type_name.clone(), Arc::clone(&bf));
        self.core_broker()
            .lock_mut()?
            .worker_mut()
            .store_mut()
            .register_broker_factory_manifest(
                type_name.as_str(),
                juiz_lock(&bf)?.profile_full()?.try_into()?,
            )?;
        self.core_broker()
            .lock_mut()?
            .worker_mut()
            .store_mut()
            .broker_proxies
            .register_factory(juiz_lock(&bf)?.broker_proxy_factory.clone())?;
        log::trace!(
            "System::register_broker_factories_wrapper(BrokerFactory(type_name={:?})) exit",
            type_name
        );
        Ok(bf)
    }

    fn broker_factories_wrapper(
        &self,
        type_name: &str,
    ) -> JuizResult<Arc<Mutex<BrokerFactoriesWrapper>>> {
        match self.store.lock()?.broker_factories.get(type_name) {
            None => Err(broker_factory_not_found(
                type_name,
                JuizError::BrokerFactoryCanNotFoundError {
                    type_name: type_name.to_string(),
                },
            )),
            Some(bf) => Ok(bf.clone()),
        }
    }

    /// conf のプラグインにも組み込みにも無い種類なら、置き場所 (`juiz broker install`) から読み込んで登録する
    /// (docs/spec/broker-plugin-abi.md §6.4 の 3)。置き場所にも無ければ何もしない
    pub(crate) fn load_installed_broker_factory(&mut self, type_name: &str) -> JuizResult<bool> {
        if self.has_broker_factory(type_name)? {
            return Ok(true);
        }
        let Some(entry) = crate::brokers::installed::load_installed_broker(type_name)? else {
            return Ok(false);
        };
        let (bf, bpf) = crate::brokers::cabi::cabi_broker_factories(entry, self.core_broker().clone())?;
        self.register_broker_factories_wrapper(BrokerFactoriesWrapper::new(None, bf, bpf)?)?;
        Ok(true)
    }

    pub fn create_broker(&mut self, manifest: &Value) -> JuizResult<BrokerPtr> {
        log::trace!("【呼出】System::create_broker({manifest:}) called");
        let type_name = obj_get_str(manifest, "type_name")?;
        self.load_installed_broker_factory(type_name)?;
        let bf = self.broker_factories_wrapper(type_name)?;
        let b = juiz_lock(&bf)?
            .create_broker(&manifest)
            .context("BrokerFactoriesWrapper.create_broker() failed in System::create_broker()")?;
        self.register_broker(b)
        //        Ok(b)
    }

    pub(crate) fn register_broker(&self, broker: BrokerPtr) -> JuizResult<BrokerPtr> {
        //let type_name = broker.lock()?.type_name().to_owned();
        //log::info!("System::register_broker(type_name={type_name:}) called");
        //self.store.lock_mut()?.brokers.insert(type_name.clone(), broker.clone());
        //let p: Value  = broker.lock()?.profile_full()?.try_into()?;
        self.store.lock_mut()?.register_broker(broker)
        //log::info!(" - profile: {p}");
        //self.core_broker().lock_mut()?.worker_mut().store_mut().register_broker_manifest(type_name.as_str(), p)?;
        //Ok(broker)
    }

    pub fn create_broker_proxy(
        &mut self,
        manifest: &Value,
    ) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        log::trace!("【呼出】System::create_broker_proxy({manifest:}) called");
        if let Ok(type_name) = obj_get_str(manifest, "type_name") {
            self.load_installed_broker_factory(type_name)?;
        }
        //self.core_broker().lock_mut().cre
        let bp = self
            .core_broker()
            .lock()?
            .create_broker_proxy(manifest.clone())?;
        self.register_broker_proxy(bp)
    }

    pub(crate) fn register_broker_proxy(
        &mut self,
        broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
    ) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        let type_name = juiz_borrow(&broker_proxy)
            .context("Locking broker to get type_name failed.")?
            .type_name()
            .to_string();
        log::trace!("【呼出】System::register_broker(type_name={type_name:}) called");
        self.core_broker()
            .lock_mut()?
            .worker_mut()
            .store_mut()
            .broker_proxies
            .register(broker_proxy.clone())?;
        Ok(broker_proxy)
    }

    pub fn process_list(&self, recursive: bool) -> JuizResult<Vec<ProcessIdentifier>> {
        // つながった System の木に沿って問い合わせ、同じ System を 2 度数えない (issue #559)
        let plan = self.core_broker().lock()?.walk_plan_if(recursive)?;
        log::trace!("【呼出】System::process_list({recursive})が呼ばれました。");
        let mut local_processes = self.core_broker().lock()?.worker().store().processes_id();
        log::debug!("【process_list】ローカルなプロセスのリストは {local_processes:?}");
        if recursive {
            for (_, proxy) in self
                .core_broker()
                .lock()?
                .worker()
                .store()
                .broker_proxies
                .objects()
                .iter()
            {
                let Some(via) = plan.via_for(&*juiz_borrow(proxy)?) else {
                    continue;
                };
                // log::trace!("process_list for proxy ()");
                log::debug!("BrokerProxyに対してprocess_listを試みます。");
                for v in walk::with_via(&via, || juiz_borrow(proxy)?.process_list(recursive, None))?.iter() {
                    log::debug!(" - {v} が追加されます");
                    local_processes.push(v.clone());
                }
            }
        }
        log::debug!("ids: {local_processes:?}");
        return Ok(local_processes);
    }

    pub fn container_list(&self, recursive: bool) -> JuizResult<Vec<ContainerIdentifier>> {
        // つながった System の木に沿って問い合わせ、同じ System を 2 度数えない (issue #559)
        let plan = self.core_broker().lock()?.walk_plan_if(recursive)?;
        log::trace!("【呼出】System::container_list() called");
        let mut local_containers = self.core_broker().lock()?.worker().store().containers_id();
        if recursive {
            for (_, proxy) in self
                .core_broker()
                .lock()?
                .worker()
                .store()
                .broker_proxies
                .objects()
                .iter()
            {
                let Some(via) = plan.via_for(&*juiz_borrow(proxy)?) else {
                    continue;
                };
                for c in walk::with_via(&via, || juiz_borrow(proxy)?.container_list(recursive, None))?.iter() {
                    local_containers.push(c.clone());
                }
            }
        }
        log::debug!("ids: {local_containers:?}");
        return Ok(local_containers);
    }

    pub fn container_process_list(&self, recursive: bool) -> JuizResult<Vec<ProcessIdentifier>> {
        // つながった System の木に沿って問い合わせ、同じ System を 2 度数えない (issue #559)
        let plan = self.core_broker().lock()?.walk_plan_if(recursive)?;
        log::trace!("【呼出】System::container_process_list() called");
        let mut local_processes = self
            .core_broker()
            .lock()?
            .worker()
            .store()
            .container_processes_id();
        for (_, proxy) in self
            .core_broker()
            .lock()?
            .worker()
            .store()
            .broker_proxies
            .objects()
            .iter()
        {
            let Some(via) = plan.via_for(&*juiz_borrow(proxy)?) else {
                continue;
            };
            for v in walk::with_via(&via, || {
                juiz_borrow(proxy)?.container_process_list(recursive, None)
            })?
            .iter()
            {
                local_processes.push(v.clone());
            }
        }
        log::debug!("ids: {local_processes:?}");
        Ok(local_processes)
    }

    pub fn any_process_list(&self, recursive: bool) -> JuizResult<Vec<ProcessIdentifier>> {
        log::trace!("【呼出】System::any_process_list() called");
        let mut ps = self.process_list(recursive)?;
        let mut cps = self.container_process_list(recursive)?;
        cps.append(&mut ps);
        return Ok(cps);
    }

    pub fn ec_list(&self, recursive: bool) -> JuizResult<Vec<Value>> {
        // つながった System の木に沿って問い合わせ、同じ System を 2 度数えない (issue #559)
        let plan = self.core_broker().lock()?.walk_plan_if(recursive)?;
        log::trace!("【呼出】System::ec_list() called");
        let mut local_ecs = self
            .core_broker()
            .lock()?
            .worker()
            .store()
            .ecs
            .list_manifests()?;
        if recursive {
            for (_, proxy) in self
                .core_broker()
                .lock()?
                .worker()
                .store()
                .broker_proxies
                .objects()
                .iter()
            {
                let Some(via) = plan.via_for(&*juiz_borrow(proxy)?) else {
                    continue;
                };
                log::trace!("ec_list for proxy ()");
                for v in get_array(&walk::with_via(&via, || juiz_borrow(proxy)?.ec_list(recursive))?)?.iter() {
                    local_ecs.push(v.clone());
                }
            }
        }
        log::debug!("ids: {local_ecs:?}");
        return Ok(local_ecs);
    }

    //
    // pub fn ec_from_id(&self, id: &Identifier) -> JuizResult<Arc<Mutex<dyn ExecutionContextFunction>>> {
    //     log::trace!("System::ec_from_id(id={id:}) called");
    //     let s = IdentifierStruct::try_from(id.clone()).unwrap();
    //     if s.broker_type_name == "core" {
    //         return self.core_broker().lock()?.worker().store().ecs.get(id);
    //     }
    //     self.ec_proxy(id)
    // }
}

fn param_map(juiz_homepath: PathBuf) -> HashMap<&'static str, String> {
    HashMap::from([("${HOME}", juiz_homepath.to_str().unwrap().to_owned())])
}

fn merge_home_manifest(manifest: Value) -> JuizResult<Value> {
    log::trace!("【呼出】merge_home_manifest({manifest}) called");
    match home_dir() {
        Some(homepath) => {
            log::debug!("HOME検出 ({homepath:?})");
            let juiz_homepath = homepath.join(".juiz");
            let juiz_conf_homepath = juiz_homepath.join("conf");
            let juiz_default_conf_filepath = juiz_conf_homepath.join("default.conf");
            if juiz_default_conf_filepath.exists() {
                log::debug!("検出$HOME/.juiz/conf/default.conf");
                let system_manifest = yaml_conf_load_with(
                    juiz_default_conf_filepath.to_str().unwrap().to_owned(),
                    param_map(juiz_homepath),
                )?;
                log::debug!(" - system_manifest: {system_manifest:}");
                let merged_manifest = manifest_merge(system_manifest, &manifest)?;
                log::debug!(" - merged manifest: {merged_manifest:}");
                return Ok(merged_manifest);
            } else {
                log::debug!("未検出：$HOME/.juiz/conf/default.conf");
            }
        }
        None => {}
    }

    Ok(manifest)
}

/// コンソール窓の × で閉じたとき (`CTRL_CLOSE_EVENT`) の後始末 (docs/spec/app-package.md §17.4、#395)。
///
/// CRT は CTRL_CLOSE_EVENT を SIGBREAK に変えて旗を立てるが、そのハンドラが戻ると OS がすぐプロセスを
/// 止めるので、[`System::wait_for_signal`] の後の後始末 (相手の System から外れる処理、#303) が走らない。
/// そこで自前のハンドラを先に呼ばれるように入れ、止める合図を立ててから最大 5 秒戻らずに待つ。
/// 後始末が終わってプロセスが終われば、待っている途中でもそのまま終わる。
mod console_close {
    use std::sync::atomic::{AtomicBool, Ordering};

    static REQUESTED: AtomicBool = AtomicBool::new(false);

    /// 窓が閉じられた (ログオフ・シャットダウンも含む) か
    pub(super) fn requested() -> bool {
        REQUESTED.load(Ordering::Relaxed)
    }

    /// ハンドラから戻らずに待つ最長の時間。OS は約 5 秒でプロセスを止める
    #[cfg(windows)]
    const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

    #[cfg(windows)]
    pub(super) fn install() {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| unsafe {
            // 後から入れたハンドラが先に呼ばれる。CTRL_C・CTRL_BREAK は FALSE を返して CRT (signal_hook) に任せる
            if SetConsoleCtrlHandler(Some(handler), 1) == 0 {
                crate::prelude::log::warn!("SetConsoleCtrlHandler failed; closing the console window may skip the cleanup");
            }
        });
    }

    #[cfg(windows)]
    unsafe extern "system" fn handler(ctrl_type: u32) -> windows_sys::core::BOOL {
        use windows_sys::Win32::System::Console::{
            CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
        };
        match ctrl_type {
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
                REQUESTED.store(true, Ordering::Relaxed);
                // 戻ると OS がすぐプロセスを止めるので、後始末が終わってプロセスが終わるまで待つ
                std::thread::sleep(WAIT);
                1
            }
            _ => 0,
        }
    }
}
