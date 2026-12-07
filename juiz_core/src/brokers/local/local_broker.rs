//! local ブローカーのサーバー側 (issue #748)

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
        Arc, Mutex,
    },
    time::Duration,
};

use juiz_sdk::anyhow::anyhow;

use super::{LocalRequest, LOCAL_TYPE_NAME};
use crate::brokers::{
    core_broker::CoreBrokerPtr, localize_request, Broker, BrokerFactory, BrokerPtr, CRUDBroker,
};
use crate::prelude::*;

/// 止める合図を確かめる間隔
const POLL_INTERVAL: Duration = Duration::from_millis(100);

pub(crate) struct LocalBroker {
    crud_broker: Arc<Mutex<CRUDBroker>>,
    receiver: Arc<Mutex<Receiver<LocalRequest>>>,
    stopping: Arc<AtomicBool>,
    thread_handle: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for LocalBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalBroker").finish()
    }
}

impl LocalBroker {
    fn new(
        core_broker: CoreBrokerPtr,
        manifest: Value,
        receiver: Arc<Mutex<Receiver<LocalRequest>>>,
    ) -> JuizResult<Self> {
        Ok(LocalBroker {
            crud_broker: Arc::new(Mutex::new(CRUDBroker::new(core_broker, manifest)?)),
            receiver,
            stopping: Arc::new(AtomicBool::new(false)),
            thread_handle: None,
        })
    }
}

impl Broker for LocalBroker {
    fn start(&mut self) -> JuizResult<()> {
        log::trace!("LocalBroker::start() called");
        self.stopping.store(false, Ordering::SeqCst);
        let (dispatcher, own_name) = {
            let crud = juiz_lock(&self.crud_broker)?;
            (crud.dispatcher(), crud.name())
        };
        let receiver = self.receiver.clone();
        let stopping = self.stopping.clone();
        // 受信待ちも処理もブロッキングなので、tokio のタスクではなく普通のスレッドで回す。
        // tokio のタスク内だと、ec_destroy などで処理中にランタイムを drop したときに panic する (issue #231)
        self.thread_handle = Some(
            std::thread::Builder::new()
                .name("local_broker".to_owned())
                .spawn(move || {
                    let receiver = match receiver.lock() {
                        Ok(r) => r,
                        Err(_) => {
                            log::error!("LocalBroker: the receiver lock is poisoned");
                            return;
                        }
                    };
                    while !stopping.load(Ordering::SeqCst) {
                        let request = match receiver.recv_timeout(POLL_INTERVAL) {
                            Ok(r) => r,
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => break,
                        };
                        let LocalRequest {
                            mut map,
                            context,
                            reply,
                        } = request;
                        let _cx = context.attach();
                        // CRUDBrokerProxyAdapter は core の識別子を local://local/... にして返すので、
                        // 自分を指す識別子を core://core/... に戻す (他の CRUD 系のブローカーと同じ)
                        localize_request(&mut map, LOCAL_TYPE_NAME, &own_name);
                        // 失敗も応答として返す。クライアントはタイムアウトを待たずにエラーを受け取る
                        let result = dispatcher.on_capsule_map_request(map, None);
                        if let Err(e) = &result {
                            log::debug!("LocalBroker: the request failed. {e:#}");
                        }
                        // 送れないのはクライアントが待つのをやめたとき。応答は捨てる
                        let _ = reply.send(result);
                    }
                    log::debug!("LocalBroker thread end");
                })?,
        );
        juiz_lock(&self.crud_broker)?.set_started();
        Ok(())
    }

    fn wait_until_started(&mut self, _timeout: Duration) -> JuizResult<()> {
        // start() の中でスレッドを始めているので、待つことは無い
        if juiz_lock(&self.crud_broker)?.is_started() {
            Ok(())
        } else {
            Err(anyhow!(JuizError::TimeoutError {}))
        }
    }

    fn stop(&mut self) -> JuizResult<()> {
        log::debug!("LocalBroker::stop() called");
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread_handle.take() {
            handle.join().map_err(|_| {
                anyhow!(JuizError::BrokerStopFailedError {
                    type_name: LOCAL_TYPE_NAME.to_owned(),
                })
            })?;
        }
        juiz_lock(&self.crud_broker)?.clear_started();
        Ok(())
    }

    fn identifier(&self) -> BrokerIdentifier {
        self.crud_broker.lock().unwrap().identifier()
    }

    fn profile(&self) -> BrokerProfile {
        self.crud_broker.lock().unwrap().profile()
    }
}

struct LocalBrokerFactory {
    core: ObjectCore,
    core_broker: CoreBrokerPtr,
    receiver: Arc<Mutex<Receiver<LocalRequest>>>,
}

impl JuizObjectCoreHolder for LocalBrokerFactory {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for LocalBrokerFactory {}

impl BrokerFactory for LocalBrokerFactory {
    fn create_broker(&self, manifest: Value) -> JuizResult<BrokerPtr> {
        log::trace!("LocalBrokerFactory::create_broker(manifest={manifest}) called");
        Ok(BrokerPtr::new(LocalBroker::new(
            self.core_broker.clone(),
            manifest,
            self.receiver.clone(),
        )?))
    }
}

/// local ブローカーの Factory。`receiver` は [`super::local_channel`] のブローカー側
pub(crate) fn create_local_broker_factory(
    core_broker: CoreBrokerPtr,
    receiver: Receiver<LocalRequest>,
) -> JuizResult<Arc<Mutex<dyn BrokerFactory>>> {
    Ok(Arc::new(Mutex::new(LocalBrokerFactory {
        core: ObjectCore::create_factory(
            JuizObjectClass::BrokerFactory("LocalBrokerFactory"),
            LOCAL_TYPE_NAME,
        ),
        core_broker,
        receiver: Arc::new(Mutex::new(receiver)),
    })))
}
