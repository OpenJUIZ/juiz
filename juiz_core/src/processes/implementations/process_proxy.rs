use crate::brokers::BrokerProxy;
use crate::brokers::unsupported_by_proxy;
use crate::prelude::*;
use juiz_sdk::prelude::*;
use juiz_sdk::{
    anyhow,
    connections::{ConnectionManifest, ConnectionProfile},
    manifests::ProcessProfile,
    identifier::{ConnectionIdentifier, ProcessIdentifier},
};
use std::sync::{Arc, RwLock};

pub struct ProcessProxy {
    broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
    identifier: ProcessIdentifier,
    class_name_str: String,
}

impl ProcessProxy {
    pub fn new(
        class_name: JuizObjectClass,
        identifier: ProcessIdentifier,
        broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
    ) -> JuizResult<ProcessPtr> {
        log::trace!("【呼出】ProcessProxy::new({class_name:}, {identifier}, broker_proxy)");
        let class_name_str = match class_name {
            JuizObjectClass::Process(_) => Ok("process"),
            JuizObjectClass::ContainerProcess(_) => Ok("container_process"),
            _ => Err(anyhow::Error::from(
                JuizError::ProcessProxyCanNotAcceptClassError {
                    class_name: class_name.as_str().to_string(),
                },
            )),
        }?;
        log::debug!("【作成】ProcessProxy({class_name}, {identifier})");
        Ok(ProcessPtr::new(ProcessProxy {
            broker_proxy,
            identifier,
            class_name_str: class_name_str.to_string(),
        }))
    }
}

impl std::fmt::Debug for ProcessProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessProxy")
            .field("identifier", &self.identifier)
            .field("class_name_str", &self.class_name_str)
            .finish()
    }
}

impl Process for ProcessProxy {
    fn call(&self, args: RequestMap) -> JuizResult<ResponsePtr> {
        log::trace!("ProcessProxy({})::call() called", self.identifier());
        juiz_borrow(&self.broker_proxy)?
            .any_process_call(&self.identifier(), args)
            .and_then(|v| {
                log::trace!("【完了】ProcessProxy({})::call()", self.identifier());
                Ok(v)
            })
            .or_else(|e| {
                log::error!("【失敗】ProcessProxy({})::call()", self.identifier());
                Err(e)
            })
    }

    fn call_partial(&self, args: RequestMap) -> JuizResult<ResponsePtr> {
        log::trace!("ProcessProxy({})::call_partial() called", self.identifier());
        juiz_borrow(&self.broker_proxy)?.any_process_call_partial(&self.identifier(), args)
    }

    fn is_updated(&self) -> JuizResult<bool> {
        juiz_borrow(&self.broker_proxy)?.process_is_updated(&self.identifier())
    }

    fn profile(&self) -> JuizResult<ProcessProfile> {
        juiz_borrow(&self.broker_proxy)?.any_process_profile(&self.identifier())
    }

    /// 相手の System の Process を invoke する (系をまたぐ pull、docs/spec/conditional-dataflow.md §3.5)
    fn invoke<'b>(&self) -> JuizResult<ResponsePtr> {
        juiz_borrow(&self.broker_proxy)?.process_pull(&self.identifier())
    }

    fn execute(&self) -> JuizResult<ResponsePtr> {
        Err(unsupported_by_proxy("ProcessProxy::execute"))
    }

    fn push_by(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】ProcessProxy::push_by({arg_name}, {value})");
        juiz_borrow(&self.broker_proxy)?
            .process_push_by(&self.identifier(), arg_name.to_owned(), value)
            .and_then(|v| {
                log::trace!(
                    "【完了】ProcessProxy({})::push_by({})",
                    self.identifier(),
                    arg_name
                );
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【失敗】ProcessProxy({})::push_by({})",
                    self.identifier(),
                    arg_name
                );
                Err(e)
            })
    }

    /// 別 System の Process の出力は持っていないので、空の値を返す (issue #745)
    fn get_output(&self) -> ResponsePtr {
        ResponsePtr::new()
    }

    fn notify_connected_from<'b>(
        &'b mut self,
        _source: ProcessPtr,
        manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("【呼出】ProcessProxy::notify_connected_from({manifest})");
        juiz_write(&self.broker_proxy)?
            .process_notify_connected_from(&manifest)
            .and_then(|v| {
                log::trace!(
                    "【完了】ProcessProxy({})::notify_connect_to()",
                    self.identifier()
                );
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【失敗】ProcessProxy({})::notify_connect_to()",
                    self.identifier()
                );
                Err(e)
            })
    }

    fn try_connect_to(
        &mut self,
        _destination: ProcessPtr,
        manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("【呼出】ProcessProxy::try_connect_to({manifest})");
        juiz_write(&self.broker_proxy)?
            .process_try_connect_to(&manifest)
            .and_then(|v| {
                log::trace!(
                    "【完了】ProcessProxy({})::try_connect_to()",
                    self.identifier()
                );
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【失敗】ProcessProxy({})::try_connect_to()",
                    self.identifier()
                );
                Err(e)
            })
    }

    fn source_connections(&self) -> JuizResult<Vec<&Box<dyn SourceConnection>>> {
        log::trace!("【呼出】ProcessProxy::source_connections()");
        Err(unsupported_by_proxy("ProcessProxy::source_connections"))
    }

    fn destination_connections(&self) -> JuizResult<Vec<&Box<dyn DestinationConnection>>> {
        log::trace!("【呼出】ProcessProxy::destination_connections()");
        Err(unsupported_by_proxy("ProcessProxy::destination_connections"))
    }

    /// 相手の System の接続を外す。`connection_identifier` は相手の System での ID
    fn disconnect(
        &mut self,
        connection_identifier: &ConnectionIdentifier,
    ) -> JuizResult<Option<ConnectionProfile>> {
        juiz_write(&self.broker_proxy)?
            .connection_destroy(connection_identifier)
            .map(Some)
    }

    fn p_apply(&mut self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        log::trace!(
            "【呼出】ProcessProxy({})::p_aplly({arg_name}, {value:})",
            self.identifier()
        );
        juiz_write(&self.broker_proxy)?
            .process_p_apply(&self.identifier(), arg_name, value)
            .and_then(|v| {
                log::trace!(
                    "【完了】ProcessProxy({})::p_aplly({arg_name})",
                    self.identifier()
                );
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【失敗】ProcessProxy({})::p_aplly({arg_name})",
                    self.identifier()
                );
                Err(e)
            })
    }

    /// 相手の System の p_apply を呼ぶ。新しいブローカー API は足さない
    /// (docs/spec/conditional-dataflow.md §3.4)。受け手は読み出しロックで受ける
    fn apply_by(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        log::trace!(
            "【呼出】ProcessProxy({})::apply_by({arg_name})",
            self.identifier()
        );
        let mut broker = juiz_write(&self.broker_proxy)?;
        let result = if self.class_name_str == "container_process" {
            broker.container_process_p_apply(&self.identifier(), arg_name, value)
        } else {
            broker.process_p_apply(&self.identifier(), arg_name, value)
        };
        result.or_else(|e| {
            log::error!(
                "【失敗】ProcessProxy({})::apply_by({arg_name})。エラーは ({e})",
                self.identifier()
            );
            Err(e)
        })
    }

    fn purge(&mut self) -> JuizResult<()> {
        log::trace!("【呼出】ProcessProxy({})::purge()", self.identifier());
        Err(unsupported_by_proxy("ProcessProxy::purge"))
    }

    fn identifier(&self) -> ProcessIdentifier {
        let id = self.identifier.clone();
        log::debug!("【identifier】id = {id}");
        return id;
    }

    fn openapi_spec(&self) -> JuizResult<Value> {
        log::trace!(
            "【呼出】ProcessProxy({})::openapi_spec()",
            self.identifier()
        );
        let broker = juiz_borrow(&self.broker_proxy)?;
        if self.class_name_str == "container_process" {
            broker.container_process_openapi_spec(&self.identifier())
        } else {
            broker.process_openapi_spec(&self.identifier())
        }
    }
}
