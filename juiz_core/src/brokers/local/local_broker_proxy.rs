//! local ブローカーのクライアント側 (issue #748)

use std::{
    collections::HashMap,
    sync::{mpsc, Arc, Mutex, RwLock},
    time::Duration,
};

use juiz_sdk::anyhow::anyhow;

use super::{LocalRequest, LOCAL_TYPE_NAME};
use crate::brokers::{
    crud::crud_broker_proxy::payload_to_map, BrokerProxy, BrokerProxyFactory, CRUDBrokerProxy,
    CRUDBrokerProxyAdapter,
};
use crate::core::CoreWorker;
use crate::prelude::*;
use crate::telemetry::TraceContext;

/// 応答の待ち時間 (メッセンジャー系のときと同じ 3 秒)
const TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) struct LocalBrokerProxy {
    /// BrokerProxy の名前 (local://<name>/...。core の BrokerProxy として作られると "core")
    name: String,
    sender: mpsc::Sender<LocalRequest>,
}

impl LocalBrokerProxy {
    fn request(
        &self,
        method_name: &str,
        class_name: &str,
        function_name: &str,
        mut map: CapsuleMap,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("LocalBrokerProxy::{method_name}({class_name}, {function_name}) called");
        for (k, v) in param.iter() {
            map.set_param(k, v);
        }
        map.set_param("method_name", method_name)
            .set_param("class_name", class_name)
            .set_param("function_name", function_name)
            // どの名前でアクセスしたかをブローカーに伝える (IPC・C ABI と同じ)
            .set_param("accessed_broker_name", self.name.as_str());
        let (reply, receiver) = mpsc::channel();
        self.sender
            .send(LocalRequest {
                map,
                // ブローカーのスレッドへ、今の文脈も渡す (docs/spec/telemetry.md §7.6)
                context: TraceContext::current(),
                reply,
            })
            .map_err(|_| anyhow!(JuizError::LocalBrokerProxySendError {}))?;
        let result = receiver.recv_timeout(TIMEOUT).map_err(|e| {
            log::error!("LocalBrokerProxy: {class_name}/{function_name} failed. {e}");
            anyhow!(JuizError::LocalBrokerProxyReceiveTimeoutError { error: e })
        })?;
        // サーバー側の失敗は、IPC・C ABI と同じく BrokerProxyRemoteError にする (issue #231)
        result.map_err(|e| {
            anyhow!(JuizError::BrokerProxyRemoteError {
                class_name: class_name.to_owned(),
                function_name: function_name.to_owned(),
                message: format!("{e:#}"),
            })
        })
    }
}

impl CRUDBrokerProxy for LocalBrokerProxy {
    fn create(
        &self,
        class_name: &str,
        function_name: &str,
        payload: Value,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        self.request(
            "create",
            class_name,
            function_name,
            payload_to_map(payload)?,
            param,
        )
    }

    fn delete(
        &self,
        class_name: &str,
        function_name: &str,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        self.request(
            "delete",
            class_name,
            function_name,
            CapsuleMap::new(),
            param,
        )
    }

    fn read(
        &self,
        class_name: &str,
        function_name: &str,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        self.request("read", class_name, function_name, CapsuleMap::new(), param)
    }

    fn update(
        &self,
        class_name: &str,
        function_name: &str,
        payload: CapsuleMap,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        self.request("update", class_name, function_name, payload, param)
    }
}

struct LocalBrokerProxyFactory {
    core: ObjectCore,
    sender: mpsc::Sender<LocalRequest>,
}

impl JuizObjectCoreHolder for LocalBrokerProxyFactory {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for LocalBrokerProxyFactory {}

impl BrokerProxyFactory for LocalBrokerProxyFactory {
    fn create_broker_proxy(
        &self,
        _core_worker: &CoreWorker,
        manifest: Value,
    ) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        log::trace!("LocalBrokerProxyFactory::create_broker_proxy(manifest={manifest}) called");
        let name = obj_get_str(&manifest, "name")?;
        let sender = self.sender.clone();
        Ok(CRUDBrokerProxyAdapter::new(
            "LocalBrokerProxy",
            LOCAL_TYPE_NAME,
            name,
            Box::new(LocalBrokerProxy {
                name: name.to_owned(),
                sender,
            }),
        )?)
    }

    fn profile_full(&self) -> JuizResult<Value> {
        Ok(jvalue!({
            "type_name": self.type_name()
        }))
    }
}

/// local ブローカーの BrokerProxy の Factory。`sender` は [`super::local_channel`] のクライアント側
pub(crate) fn create_local_broker_proxy_factory(
    sender: mpsc::Sender<LocalRequest>,
) -> JuizResult<Arc<Mutex<dyn BrokerProxyFactory>>> {
    Ok(Arc::new(Mutex::new(LocalBrokerProxyFactory {
        core: ObjectCore::create_factory(
            JuizObjectClass::BrokerProxyFactory("LocalBrokerProxyFactory"),
            LOCAL_TYPE_NAME,
        ),
        sender,
    })))
}
