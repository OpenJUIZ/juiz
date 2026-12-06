use crate::brokers::ContainerBrokerProxy;
use juiz_sdk::{
    anyhow::anyhow, log, manifests::ContainerIdentifier, manifests::ContainerProfile, prelude::*,
};
use std::str::FromStr;

use super::{api, rewrite_to_accessed_broker, CallbackTable, NamespaceFilter};
use crate::core::container_profile_value;

pub(super) fn register_create(t: &mut CallbackTable) {
    t.on(&api::CONTAINER_CREATE, |cb, args| {
        log::debug!("[CREATE] container/create called");
        let manifest_value = args.get("__manifest__")?.extract_value()?;
        // model は conf でだけ書ける。manifest を読む前に断る (docs/spec/container-model.md §5.5)
        crate::models::reject_model_from_api(&manifest_value)?;
        let manifest: ContainerManifest = serde_json::from_value(manifest_value)?;
        let profile: ContainerProfile = cb.lock_mut()?.container_create(&manifest, args)?;
        // container/profile と同じく identifier と class_name を添える (issue #370)
        Ok(container_profile_value(&profile)?.into())
    });
}

fn identifier_param(args: &CapsuleMap) -> JuizResult<String> {
    args.get_param("identifier").cloned().ok_or_else(|| {
        anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
            key_name: "identifier".to_owned()
        })
    })
}

pub(super) fn register_read(t: &mut CallbackTable) {
    t.on(&api::CONTAINER_PROFILE, |cb, args| {
        log::debug!("[READ  ] container/profile called");
        let container_id: ContainerIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        let profile: ContainerProfile = cb.lock()?.container_profile(&container_id)?;
        Ok(container_profile_value(&profile)?.into())
    });
    // 3D モデル (docs/spec/container-model.md §6)。identifier は ID か名前
    t.on(&api::CONTAINER_MODEL_INFO, |cb, args| {
        log::debug!("[READ  ] container/model_info called");
        let identifier = identifier_param(&args)?;
        Ok(cb.lock()?.container_model_info(&identifier)?.into())
    });
    t.on(&api::CONTAINER_MODEL, |cb, args| {
        log::debug!("[READ  ] container/model called");
        let identifier = identifier_param(&args)?;
        Ok(cb.lock()?.container_model(&identifier)?.into())
    });
    t.on(&api::CONTAINER_LIST, |cb, args| {
        log::debug!("[READ  ] container/list called");
        let recursive: bool = bool::from_str(
            args.get_param("recursive")
                .cloned()
                .unwrap_or_else(|| "false".to_owned())
                .as_str(),
        )?;
        let filter = NamespaceFilter::from_args(&args)?;
        let profiles = cb.lock()?.container_list(recursive, None)?;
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
}

pub(super) fn register_delete(t: &mut CallbackTable) {
    t.on(&api::CONTAINER_DESTROY, |cb, args| {
        log::debug!("[UPDATE] container/destroy called");
        let id: ContainerIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        let v = cb.lock_mut()?.container_destroy(&id)?;
        Ok(serde_json::to_value(v)?.into())
    });
}
