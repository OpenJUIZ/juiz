use crate::brokers::ExecutionContextBrokerProxy;
use crate::ecs::ExecutionContextManifest;
use juiz_sdk::{anyhow::anyhow, log, prelude::*};
use std::str::FromStr;

use super::{api, CallbackTable, NamespaceFilter};

pub(super) fn register_create(t: &mut CallbackTable) {
    t.on(&api::EC_CREATE, |cb, args| {
        log::debug!("[CREATE] ec/create called");
        let manifest = ExecutionContextManifest::try_from(args.get("__manifest__")?.extract_value()?)?;
        Ok(value_to_capsule(Value::try_from(cb.lock_mut()?.ec_create(&manifest)?)?))
    });
}

pub(super) fn register_read(t: &mut CallbackTable) {
    t.on(&api::EC_PROFILE, |cb, args| {
        log::debug!("[READ  ] ec/profile called");
        let id = args.get_param("identifier").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "identifier".to_owned()
            })
        })?;
        Ok(value_to_capsule(Value::try_from(cb.lock()?.ec_profile(id)?)?))
    });
    t.on(&api::EC_LIST, |cb, args| {
        log::debug!("[READ  ] ec/list called");
        let recursive_str = args
            .get_param("recursive")
            .cloned()
            .unwrap_or_else(|| "false".to_owned());
        let recursive: bool = FromStr::from_str(recursive_str.as_str())?;
        let filter = NamespaceFilter::from_args(&args)?;
        let ids = cb
            .lock()?
            .ec_list(recursive)?
            .into_iter()
            .filter(|id| {
                // 識別子として読めないものは絞り込むときだけ落とす
                IdentifierStruct::try_from(id.clone())
                    .ok()
                    .map_or(!filter.is_active(), |id| filter.matches(&id.namespace))
            })
            .map(Value::from)
            .collect::<Vec<Value>>();
        Ok(value_to_capsule(Value::from(ids)))
    });
    t.on(&api::EC_GET_STATE, |cb, args| {
        log::debug!("[READ  ] ec/get_state called");
        let id = args.get_param("identifier").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "identifier".to_owned()
            })
        })?;
        Ok(value_to_capsule(serde_json::to_value(cb.lock()?.ec_get_state(id)?)?))
    });
}

pub(super) fn register_update(t: &mut CallbackTable) {
    t.on(&api::EC_START, |cb, args| {
        log::debug!("[UPDATE] ec/start called");
        let id = args.get_param("identifier").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "identifier".to_owned()
            })
        })?;
        cb.lock_mut()?.ec_start(id)?;
        Ok(value_to_capsule(jvalue!({})))
    });
    t.on(&api::EC_STOP, |cb, args| {
        log::debug!("[UPDATE] ec/stop called");
        let id = args.get_param("identifier").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "identifier".to_owned()
            })
        })?;
        cb.lock_mut()?.ec_stop(id)?;
        Ok(value_to_capsule(jvalue!({})))
    });
}

pub(super) fn register_delete(t: &mut CallbackTable) {
    t.on(&api::EC_DESTROY, |cb, args| {
        log::debug!("[DELETE] ec/destroy called");
        let id = args.get_param("identifier").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "identifier".to_owned()
            })
        })?;
        Ok(value_to_capsule(Value::try_from(cb.lock_mut()?.ec_destroy(id)?)?))
    });
}
