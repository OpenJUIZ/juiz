//! 型の登録所の API (issue #193)
//!
//! - `type/list`: 登録している名前付き型 (`TypeEntry` の配列)
//! - `type/schema?identifier=<完全名>@sha256:…`: 型参照 `{name, fingerprint, avro}`。完全名だけでもよい
use crate::brokers::TypeBrokerProxy;
use juiz_sdk::{anyhow::anyhow, log, prelude::*};

use super::{api, CallbackTable};

pub(super) fn register_read(t: &mut CallbackTable) {
    t.on(&api::TYPE_LIST, |cb, _args| {
        log::debug!("[READ  ] type/list called");
        Ok(serde_json::to_value(cb.lock()?.type_list()?)?.into())
    });
    t.on(&api::TYPE_SCHEMA, |cb, args| {
        log::debug!("[READ  ] type/schema called");
        let identifier = args.get_param("identifier").cloned().ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "identifier".to_owned()
            })
        })?;
        Ok(serde_json::to_value(cb.lock()?.type_schema(&identifier)?)?.into())
    });
}
