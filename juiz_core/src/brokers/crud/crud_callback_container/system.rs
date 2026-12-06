use juiz_sdk::{
    anyhow::anyhow,
    log,
    prelude::*,
    value::{jvalue, value_to_capsule, Value},
};
use std::path::PathBuf;

use crate::brokers::SystemBrokerProxy;

use super::{api, CallbackTable};

pub(super) fn register_read(t: &mut CallbackTable) {
    t.on(&api::SYSTEM_PROFILE, |cb, args| {
        log::debug!("[READ  ] system/profile called");
        let recursive = args.get_param("recursive").is_some_and(|v| v == "true");
        if recursive {
            Ok(value_to_capsule(
                // 通ってきた System は CRUDBroker が置いている (issue #559)
                cb.lock()?
                    .system_profile_recursive_via(&crate::brokers::walk::current_via())?,
            ))
        } else {
            Ok(value_to_capsule(cb.lock()?.system_profile()?))
        }
    });
    // つながった System の木 (UUID だけ、issue #559)。通ってきた System は CRUDBroker が置いている
    t.on(&api::SYSTEM_WALK, |cb, _args| {
        log::debug!("[READ  ] system/walk called");
        Ok(value_to_capsule(
            cb.lock()?
                .system_walk_via(&crate::brokers::walk::current_via())?,
        ))
    });
    t.on(&api::SYSTEM_UUID, |cb, _args| {
        log::debug!("[READ  ] system/uuid called");
        Ok(value_to_capsule(cb.lock()?.system_uuid()?))
    });
    t.on(&api::SYSTEM_FILESYSTEM_LIST, |cb, _args| {
        log::debug!("[READ  ] system/filesystem_list called");
        let param = _args.get_params();
        let path = param.get("path").cloned().unwrap_or_else(|| ".".to_owned());
        Ok(value_to_capsule(
            cb.lock()?.system_filesystem_list(PathBuf::from(path))?,
        ))
    });
}

pub(super) fn register_update(t: &mut CallbackTable) {
    t.on(&api::SYSTEM_ADD_SUBSYSTEM, |cb, args| {
        log::debug!("[UPDATE] system/add_subsystem called");
        let param = args.get_params();
        let mut manif: Value = args.get("profile")?.extract_value()?;
        match manif.as_object_mut() {
            Some(obj) => {
                let accessed_broker_id =
                    jvalue!(param.get("accessed_broker_id").cloned().unwrap_or_default());
                obj.insert("accessed_broker_id".to_owned(), accessed_broker_id);
            }
            None => {}
        }
        Ok(value_to_capsule(
            // ロックは CoreBrokerPtr 側で必要なときだけ取る (issue #159)
            match cb.system_add_subsystem(manif) {
                Ok(v) => Ok(v),
                Err(e) => {
                    log::error!("system_add_subsystem() failed. Error: {e:}");
                    Err(e)
                }
            }?,
        ))
    });
    t.on(&api::SYSTEM_ADD_MASTERSYSTEM, |cb, args| {
        log::debug!("[UPDATE] system/add_mastersystem called");
        let param = args.get_params();
        let mut manif: Value = args.get("profile")?.extract_value()?;
        match manif.as_object_mut() {
            Some(obj) => {
                let accessed_broker_id =
                    jvalue!(param.get("accessed_broker_id").cloned().unwrap_or_default());
                obj.insert("accessed_broker_id".to_owned(), accessed_broker_id);
            }
            None => {}
        }
        Ok(value_to_capsule(cb.system_add_mastersystem(manif)?))
    });
    t.on(&api::SYSTEM_REMOVE_SUBSYSTEM, |cb, args| {
        log::debug!("[UPDATE] system/remove_subsystem called");
        let uuid = match args.get("uuid")?.extract_value()?.as_str() {
            Some(s) => Ok(uuid::Uuid::parse_str(s)?),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_remove_subsystem need 'uuid' argument.".to_owned()
            })),
        }?;
        Ok(value_to_capsule(
            cb.lock_mut()?.system_remove_subsystem(uuid)?,
        ))
    });
    t.on(&api::SYSTEM_LOAD_PROCESS, |cb, args| {
        log::debug!("[UPDATE] system/load_process called");
        let filepath = match args.get("filepath")?.extract_value()?.as_str() {
            Some(fp_str) => Ok(fp_str.to_owned()),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_load_process need 'filepath' argument.".to_owned()
            })),
        }?;
        let language = match args.get("language")?.extract_value()?.as_str() {
            Some(lang_str) => Ok(lang_str.to_owned()),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_load_process need 'language' argument.".to_owned()
            })),
        }?;
        Ok(value_to_capsule(
            cb.lock_mut()?.system_load_process(language, filepath)?,
        ))
    });
    t.on(&api::SYSTEM_LOAD_CONTAINER, |cb, args| {
        log::debug!("[UPDATE] system/load_container called");
        let filepath = match args.get("filepath")?.extract_value()?.as_str() {
            Some(fp_str) => Ok(fp_str.to_owned()),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_load_container need 'filepath' argument.".to_owned()
            })),
        }?;
        let language = match args.get("language")?.extract_value()?.as_str() {
            Some(lang_str) => Ok(lang_str.to_owned()),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_load_container need 'language' argument.".to_owned()
            })),
        }?;
        Ok(value_to_capsule(
            cb.lock_mut()?.system_load_container(language, filepath)?,
        ))
    });
    t.on(&api::SYSTEM_LOAD_CONTAINER_PROCESS, |cb, args| {
        log::debug!("[UPDATE] system/load_container_process called");
        let filepath = match args.get("filepath")?.extract_value()?.as_str() {
            Some(fp_str) => Ok(fp_str.to_owned()),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_load_container_process need 'filepath' argument.".to_owned()
            })),
        }?;
        let language = match args.get("language")?.extract_value()?.as_str() {
            Some(lang_str) => Ok(lang_str.to_owned()),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_load_container_process need 'language' argument.".to_owned()
            })),
        }?;
        Ok(value_to_capsule(
            cb.lock_mut()?
                .system_load_container_process(language, filepath)?,
        ))
    });
    t.on(&api::SYSTEM_LOAD_COMPONENT, |cb, args| {
        log::debug!("[UPDATE] system/load_component called");
        let filepath = match args.get("filepath")?.extract_value()?.as_str() {
            Some(fp_str) => Ok(fp_str.to_owned()),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_load_container need 'filepath' argument.".to_owned()
            })),
        }?;
        let language = match args.get("language")?.extract_value()?.as_str() {
            Some(lang_str) => Ok(lang_str.to_owned()),
            None => Err(anyhow!(JuizError::InvalidValueError {
                message: "system_load_container need 'language' argument.".to_owned()
            })),
        }?;
        let manifest: ComponentManifest =
            cb.lock_mut()?.system_load_component(language, filepath)?;
        Ok(serde_json::to_value(manifest)?.into())
    });
}
