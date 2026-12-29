use crate::brokers::ConnectionBrokerProxy;
use juiz_sdk::{
    anyhow::anyhow, identifier::ConnectionIdentifier, connections::ConnectionProfile,
    log, prelude::*,
};
use std::str::FromStr;

use super::{api, CallbackTable};

pub(super) fn register_create(t: &mut CallbackTable) {
    t.on(&api::CONNECTION_CREATE, |cb, args| {
        log::debug!("[CREATE] connection/create called");
        // 識別子は struct でも文字列でも受け付ける
        let value = args.get("__manifest__")?.extract_value()?;
        let manifest: ConnectionManifest = match serde_json::from_value(value.clone()) {
            Ok(manifest) => manifest,
            Err(_) => value.try_into()?,
        };
        let profile: ConnectionProfile = cb.connection_create(&manifest)?;
        Ok(serde_json::to_value(profile)?.into())
    });
}

pub(super) fn register_read(t: &mut CallbackTable) {
    t.on(&api::CONNECTION_PROFILE, |cb, args| {
        log::debug!("[READ  ] connection/profile called");
        let id: ConnectionIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        let profile: ConnectionProfile = cb.lock()?.connection_profile(&id)?;
        Ok(serde_json::to_value(profile)?.into())
    });
    t.on(&api::CONNECTION_LIST, |cb, args| {
        log::debug!("[READ  ] connection/list called");
        let recursive_str = args
            .get_param("recursive")
            .cloned()
            .unwrap_or_else(|| "false".to_owned());
        let recursive: bool = FromStr::from_str(recursive_str.as_str())?;
        Ok(value_to_capsule(
            cb.lock()?
                .connection_list(recursive)?
                .into_iter()
                .map(|v| -> String { v.into() })
                .collect::<Vec<String>>()
                .into(),
        ))
    });
}

pub(super) fn register_delete(t: &mut CallbackTable) {
    t.on(&api::CONNECTION_DESTROY, |cb, args| {
        log::debug!("[DELETE] connection/destroy called");
        let id: ConnectionIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        let requester_system = args.get_param("requester_system").cloned();
        let profile: ConnectionProfile = cb.connection_destroy(&id, requester_system.as_deref())?;
        Ok(serde_json::to_value(profile)?.into())
    });
}
