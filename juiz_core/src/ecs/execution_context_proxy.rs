use juiz_sdk::anyhow;
use crate::object::JuizObject;
use juiz_sdk::identifier::ProcessIdentifier;
use std::sync::{Arc, Mutex, RwLock};

use crate::brokers::BrokerProxy;
use crate::brokers::unsupported_by_proxy;
use crate::prelude::*;

use super::execution_context_control::ExecutionContextControl;

pub struct ExecutionContextProxy {
    core: ObjectCore,
    broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
}

impl ExecutionContextProxy {
    pub fn new(
        class_name: JuizObjectClass,
        identifier: &Identifier,
        broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextControl>>> {
        log::trace!("ECProxy::new({class_name:?}, {identifier}, broker_proxy) called");
        let id_struct = IdentifierStruct::try_from(identifier.clone())?;
        if !matches!(class_name, JuizObjectClass::ExecutionContext(_)) {
            return Err(anyhow::Error::from(
                JuizError::ExecutionContextProxyCanNotAcceptClassError {
                    class_name: class_name.as_str().to_string(),
                },
            ));
        }
        log::trace!("id_struct: {id_struct:?}");
        Ok(Arc::new(Mutex::new(ExecutionContextProxy {
            core: ObjectCore::new(
                identifier.clone(),
                class_name,
                id_struct.type_name.as_str(),
                id_struct.object_name.as_str(),
                id_struct.broker_name.as_str(),
                id_struct.broker_type_name.as_str(),
            ),
            broker_proxy,
        })))
    }
}

impl JuizObjectCoreHolder for ExecutionContextProxy {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for ExecutionContextProxy {
    fn profile_full(&self) -> JuizResult<Value> {
        let id = self.identifier();
        log::trace!("ProcessProxy({id})::profile_full() called");
        Value::try_from(juiz_borrow(&self.broker_proxy)?.ec_profile(&self.identifier())?)
    }
}

impl ExecutionContextControl for ExecutionContextProxy {
    fn start(&mut self) -> JuizResult<Value> {
        let id = self.identifier();
        log::trace!("ExecutionContextProxy({id})::start() called");
        juiz_write(&self.broker_proxy)?.ec_start(&self.identifier())?;
        Ok(jvalue!({}))
    }

    fn stop(&mut self) -> JuizResult<Value> {
        let id = self.identifier();
        log::trace!("ExecutionContextProxy({id})::stop() called");
        juiz_write(&self.broker_proxy)?.ec_stop(&self.identifier())?;
        Ok(jvalue!({}))
    }

    fn state(&self) -> JuizResult<super::execution_context_core::ExecutionContextState> {
        Err(unsupported_by_proxy("ExecutionContextProxy::get_state"))
    }

    fn bind(&mut self, _target_process: ProcessPtr) -> JuizResult<()> {
        Err(unsupported_by_proxy("ExecutionContextProxy::bind"))
    }

    fn unbind(&mut self, _target_process_id: ProcessIdentifier) -> JuizResult<()> {
        Err(unsupported_by_proxy("ExecutionContextProxy::unbind"))
    }
}
