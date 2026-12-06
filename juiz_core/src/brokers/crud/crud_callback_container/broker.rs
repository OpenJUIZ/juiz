use crate::brokers::BrokerBrokerProxy;
use juiz_sdk::{anyhow::anyhow, log, prelude::*};
use std::str::FromStr;

use super::{api, CallbackTable};

pub(super) fn register_read(t: &mut CallbackTable) {
    //
    t.on(&api::BROKER_PROFILE, |cb, args| {
        log::debug!("[READ  ] broker/profile called");
        let id = args.get_param("identifier").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "identifier".to_owned()
            })
        })?;
        Ok(value_to_capsule(cb.lock()?.broker_profile(id)?.into()))
    });
    t.on(&api::BROKER_LIST, |cb, args| {
        log::debug!("[READ  ] broker/list called");
        let recursive: bool = bool::from_str(
            args.get_param("recursive")
                .cloned()
                .unwrap_or_else(|| "false".to_owned())
                .as_str(),
        )?;
        let ids: Vec<String> = cb.lock()?.broker_list(recursive)?;
        Ok(Value::from(ids).into())
    });
}
