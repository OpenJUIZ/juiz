use juiz_sdk::{
    anyhow::anyhow,
    log,
    prelude::*,
    serde_json,
    topic_identifier::TopicIdentifier,
    value::{CapsulePtr, Value},
};
use uuid::Uuid;

use crate::brokers::broker_proxy::TopicBrokerProxy;

use super::{api, CallbackTable};

pub(super) fn register_read(t: &mut CallbackTable) {
    t.on(&api::TOPIC_LIST, |cb, _args| {
        log::debug!("[READ  ] topic/list called");
        let topics: Vec<TopicIdentifier> = cb.lock()?.topic_list()?;
        Ok(topics
            .into_iter()
            .map(|id| serde_json::to_value(id))
            .collect::<serde_json::Result<Value>>()?
            .into())
    });
}

pub(super) fn register_update(t: &mut CallbackTable) {
    t.on(&api::TOPIC_PUSH, |cb, args| {
        log::debug!("[UPDATE] topic/push called");
        let topic_name = args.get_param("topic_name").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "topic_name".to_owned()
            })
        })?;
        let system_uuid = match args.get_param("system_uuid") {
            Some(system_uuid_str) => Some(Uuid::parse_str(system_uuid_str)?),
            None => {
                log::warn!(
                    "CRUDBroker Callback (topic_push) can not detect 'system_uuid' parameter."
                );
                None
            }
        };
        let input = args.get("input")?;
        cb.lock()?
            .topic_push(topic_name.as_str(), input, system_uuid)
            .and(Ok(CapsulePtr::new()))
    });
    t.on(&api::TOPIC_REQUEST_SUBSCRIBE, |cb, args| {
        log::debug!("[UPDATE] topic/request_subscribe called");
        let topic_name = args.get_param("topic_name").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "topic_name".to_owned()
            })
        })?;
        let system_uuid = match args.get_param("system_uuid") {
            Some(system_uuid_str) => Some(Uuid::parse_str(system_uuid_str)?),
            None => {
                log::warn!(
                    "CRUDBroker Callback (topic_request) can not detect 'system_uuid' parameter."
                );
                None
            }
        };
        let via = crate::topics::via_from_param(args.get_param("via").map(|s| s.as_str()))?;
        cb.lock_mut()?
            .topic_request_subscribe_via(topic_name.as_str(), system_uuid, &via)
            .and_then(|v| Ok(v.into()))
    });
    t.on(&api::TOPIC_REQUEST_PUBLISH, |cb, args| {
        log::debug!("[UPDATE] topic/request_publish called");
        let topic_name = args.get_param("topic_name").ok_or_else(|| {
            anyhow!(JuizError::CRUDBrokerCanNotParameterFunctionError {
                key_name: "topic_name".to_owned()
            })
        })?;
        let system_uuid = match args.get_param("system_uuid") {
            Some(system_uuid_str) => Some(Uuid::parse_str(system_uuid_str)?),
            None => {
                log::warn!(
                    "CRUDBroker Callback (topic_request) can not detect 'system_uuid' parameter."
                );
                None
            }
        };
        let via = crate::topics::via_from_param(args.get_param("via").map(|s| s.as_str()))?;
        cb.lock_mut()?
            .topic_request_publish_via(topic_name.as_str(), system_uuid, &via)
            .and_then(|v| Ok(v.into()))
    });
}
