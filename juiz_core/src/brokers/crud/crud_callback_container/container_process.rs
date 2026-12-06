use crate::brokers::ContainerProcessBrokerProxy;
use juiz_sdk::{
    anyhow::anyhow, manifests::ContainerIdentifier, manifests::ProcessProfile, prelude::*,
    process_identifier::ProcessIdentifier,
};
use std::str::FromStr;

use super::{api, rewrite_to_accessed_broker, CallbackTable, NamespaceFilter};
use crate::core::process_profile_value;

pub(super) fn register_create(t: &mut CallbackTable) {
    t.on(&api::CONTAINER_PROCESS_CREATE, |cb, args| {
        log::debug!("[CREATE] container_process/create called");
        let container_id: ContainerIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        let manifest: ProcessManifest =
            serde_json::from_value(args.get("__manifest__")?.extract_value()?)?;
        let profile: ProcessProfile = cb
            .lock_mut()?
            .container_process_create(&container_id, &manifest)?;
        Ok(serde_json::to_value(profile)?.into())
    });
}

pub(super) fn register_read(t: &mut CallbackTable) {
    t.on(&api::CONTAINER_PROCESS_PROFILE, |cb, args| {
        log::debug!("[READ  ] container_process/profile called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        let profile: ProcessProfile = cb.lock()?.container_process_profile(&id)?;
        Ok(process_profile_value(&profile)?.into())
    });
    t.on(&api::CONTAINER_PROCESS_LIST, |cb, args| {
        log::debug!("[READ  ] container_process/list called");
        let recursive: bool = bool::from_str(
            args.get_param("recursive")
                .cloned()
                .unwrap_or_else(|| "false".to_owned())
                .as_str(),
        )?;
        let profiles: Vec<ProcessIdentifier> =
            cb.lock()?.container_process_list(recursive, None)?;
        let filter = NamespaceFilter::from_args(&args)?;
        Ok(profiles
            .into_iter()
            .filter(|id| filter.matches(&id.namespace))
            .map(|mut id| {
                rewrite_to_accessed_broker(&args, &mut id.broker_name, &mut id.broker_type_name);
                serde_json::to_value(id)
            })
            .collect::<serde_json::Result<Value>>()?
            .into())
    });
    t.on(&api::CONTAINER_PROCESS_OPENAPI_SPEC, |cb, args| {
        log::debug!("[READ  ] container_process/openapi_spec");
        let process_id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        Ok(cb
            .lock()?
            .container_process_openapi_spec(&process_id)?
            .into())
    });
}

pub(super) fn register_update(t: &mut CallbackTable) {
    t.on(&api::CONTAINER_PROCESS_CALL, |cb, args| {
        log::debug!("[UPDATE] container_process/call called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        cb.lock()?.container_process_call(&id, args)
    });
    t.on(&api::CONTAINER_PROCESS_CALL_PARTIAL, |cb, args| {
        log::debug!("[UPDATE] container_process/call_partial called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        cb.lock()?.container_process_call_partial(&id, args)
    });
    t.on(&api::CONTAINER_PROCESS_EXECUTE, |cb, args| {
        log::debug!("[UPDATE] container_process/execute called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        cb.lock()?.container_process_execute(&id)
    });
    t.on(&api::CONTAINER_PROCESS_P_APPLY, |cb, args| {
        log::debug!("[UPDATE] container_process/p_apply called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        let value = args.get("value")?;
        let arg_name = args
            .get("arg_name")?
            .extract_value()?
            .as_str()
            .and_then(|s| Some(s.to_owned()))
            .ok_or(anyhow!(JuizError::ArgumentError {
                message: "arg_name value is required".to_owned()
            }))?;
        cb.lock_mut()?
            .container_process_p_apply(&id, arg_name.as_str(), value)
    });
}

pub(super) fn register_delete(t: &mut CallbackTable) {
    t.on(&api::CONTAINER_PROCESS_DESTROY, |cb, args| {
        log::debug!("[UPDATE] container_process/destroy called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        let v = cb.lock_mut()?.container_process_destroy(&id)?;
        Ok(serde_json::to_value(v)?.into())
    });
}
