use crate::brokers::{BrokerProxy, ProcessBrokerProxy};
use juiz_sdk::{
    anyhow::anyhow, log, manifests::ProcessProfile, prelude::*,
    identifier::ProcessIdentifier, serde_json,
};
use std::str::FromStr;

use super::super::none_mark;
use super::{api, rewrite_to_accessed_broker, CallbackTable, NamespaceFilter};
use crate::core::process_profile_value;

pub(super) fn register_create(t: &mut CallbackTable) {
    t.on(&api::PROCESS_CREATE, |cb, args| {
        log::debug!("[CREATE] process/create called");
        let manifest: ProcessManifest =
            serde_json::from_value(args.get("__manifest__")?.extract_value()?)?;
        let profile: ProcessProfile = cb.lock_mut()?.process_create(&manifest)?;
        Ok(serde_json::to_value(profile)?.into())
    });
}

pub(super) fn register_read(t: &mut CallbackTable) {
    t.on(&api::PROCESS_PROFILE, |cb, args| {
        log::debug!("[READ  ] process/profile called");
        let process_id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        let profile: ProcessProfile = cb.lock()?.process_profile(&process_id)?;
        Ok(process_profile_value(&profile)?.into())
    });
    t.on(&api::PROCESS_IS_IN_CHARGE, |cb, args| {
        log::debug!("[READ  ] process/is_in_charge called");
        let id = args.get_param("identifier").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "identifier".to_owned()
            })
        })?;
        Ok(jvalue!(cb.lock()?.is_in_charge_for_process(id)?).into())
    });
    t.on(&api::PROCESS_IS_UPDATED, |cb, args| {
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        // 上流をさらに別の System までたどることがあるので、CoreBroker のロックを外してから尋ねる (issue #775)
        let p = cb.lock()?.connected_process(&id)?;
        let updated = p.lock()?.is_updated()?;
        Ok(jvalue!(updated).into())
    });
    t.on(&api::PROCESS_LIST, |cb, args| {
        let accessed_broker_id = args.get_param("accessed_broker_id");
        log::debug!(
            "[READ  ] process/listが呼ばれました。accessed_broker_idは{accessed_broker_id:?}です。"
        );
        // 3 つそろっているときだけ使う。欠けた要求で panic しない (issue #745)
        let caller_broker_profile = match (
            accessed_broker_id,
            args.get_param("accessed_broker_type"),
            args.get_param("accessed_broker_name"),
        ) {
            (Some(id), Some(type_name), Some(name)) => Some(jvalue!(
                {"identifier": id,
                "type_name": type_name,
                "name": name,
            })),
            _ => None,
        };
        let recursive: bool = bool::from_str(
            args.get_param("recursive")
                .cloned()
                .unwrap_or_else(|| "false".to_owned())
                .as_str(),
        )?;
        let filter = NamespaceFilter::from_args(&args)?;
        let profiles: Vec<ProcessIdentifier> =
            cb.lock()?.process_list(recursive, caller_broker_profile)?;
        Ok(Value::from(
            profiles
                .into_iter()
                .filter(|id| filter.matches(&id.namespace))
                .map(|mut id| {
                    rewrite_to_accessed_broker(
                        &args,
                        &mut id.broker_name,
                        &mut id.broker_type_name,
                    );
                    serde_json::to_value(id)
                })
                .collect::<serde_json::Result<Value>>()?,
        )
        .into())
    });
    t.on(&api::PROCESS_OPENAPI_SPEC, |cb, args| {
        log::debug!("[READ  ] process/openapi_spec");
        let process_id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .clone()
            .try_into()?;
        Ok(cb.lock()?.process_openapi_spec(&process_id)?.into())
    });
}

pub(super) fn register_update(t: &mut CallbackTable) {
    t.on(&api::PROCESS_CALL, |cb, args| {
        log::debug!("[UPDATE] process/call called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        cb.lock()?.process_call(&id, args)
    });
    t.on(&api::PROCESS_CALL_PARTIAL, |cb, args| {
        log::debug!("[UPDATE] process/call_partial called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        cb.lock()?.process_call_partial(&id, args)
    });
    t.on(&api::PROCESS_EXECUTE, |cb, args| {
        log::debug!("[UPDATE] process/execute called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        cb.lock()?.process_execute(&id)
    });
    t.on(&api::PROCESS_P_APPLY, |cb, args| {
        log::debug!("[UPDATE] process/p_apply called");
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
            .process_p_apply(&id, arg_name.as_str(), value)
    });
    t.on(&api::PROCESS_TRY_CONNECT_TO, |cb, args| {
        log::debug!("[UPDATE] process/try_connect_toが呼ばれました");
        let cm: ConnectionManifest = match args.try_into() {
            Ok(cm) => Ok(cm),
            Err(e) =>  {
                log::error!("【try_connect_to】ConnectionManifestへのデータ変換時にエラーが起こりました。エラー({e:?})");
                Err(e)
            }
        }?;
        let cm2 = cb.lock_mut()?.process_try_connect_to(&cm)?;
        Ok(serde_json::to_value(cm2)?.into())
    });
    t.on(&api::PROCESS_NOTIFY_CONNECTED_FROM, |cb, args| {
        log::debug!("【呼出】process/notify_connected_from({args:})");
        let cm: ConnectionManifest = match args.try_into() {
            Ok(cm) => Ok(cm),
            Err(e) => {
                log::error!(
                    "callback for 'notify_connected_from' failed in data conversion. Error({e:?})"
                );
                Err(e)
            }
        }?;
        log::debug!("【notify_connect_from】ConnectionManifestの変換成功。({cm})");
        let cp = cb.lock_mut()?.process_notify_connected_from(&cm)?;
        Ok(serde_json::to_value(cp)?.into())
    });
    t.on(&api::PROCESS_PUSH_BY, |cb, args| {
        log::debug!("[UPDATE] process/push_by called");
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
            .ok_or_else(|| {
                anyhow!(JuizError::InvalidArgumentError {
                    message: "process/push_by requires string argument 'arg_name'".to_owned()
                })
            })?
            .to_owned();
        // 系をまたいで行って戻る push でも止まらないように、読み出しロックで受ける (issue #775)
        Ok(cb.lock()?.process_push_by(&id, arg_name, value)?)
    });
    t.on(&api::PROCESS_PULL, |cb, args| {
        log::debug!("[UPDATE] process/pull called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        // 上流の実行は長いことも、こちらへ戻る pull を含むこともあるので、CoreBroker のロックを外してから呼ぶ
        // (issue #775)
        let p = cb.lock()?.connected_process(&id)?;
        let output = p.lock()?.invoke()?;
        Ok(none_mark::encode(output))
    });
}

pub(super) fn register_delete(t: &mut CallbackTable) {
    t.on(&api::PROCESS_DESTROY, |cb, args| {
        log::debug!("[UPDATE] process/destroy called");
        let id: ProcessIdentifier = args
            .get_param("identifier")
            .ok_or_else(|| {
                anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                    key_name: "identifier".to_owned()
                })
            })?
            .as_str()
            .try_into()?;
        let v = cb.lock_mut()?.process_destroy(&id)?;
        Ok(serde_json::to_value(v)?.into())
    });
}
