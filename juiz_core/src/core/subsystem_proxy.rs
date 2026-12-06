use std::{
    fmt::Display,
    sync::{Arc, RwLock},
};

use uuid::Uuid;

use crate::prelude::*;

#[derive(Clone)]
pub struct SubSystemProxy {
    uuid: Uuid,
    broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
    profile: Value,
}

impl Display for SubSystemProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!(
            "SubSystemProxy(uuid={}, broker_proxy={})",
            self.uuid.to_string(),
            self.profile
        ))
    }
}

impl SubSystemProxy {
    pub fn new(system_uuid: Uuid, broker_proxy: Arc<RwLock<dyn BrokerProxy>>) -> JuizResult<Self> {
        let profile = juiz_borrow(&broker_proxy)?.profile_full()?;
        Ok(SubSystemProxy {
            uuid: system_uuid,
            broker_proxy,
            profile,
        })
    }

    pub fn broker_proxy(&self) -> Arc<RwLock<dyn BrokerProxy>> {
        self.broker_proxy.clone()
    }

    pub fn uuid(&self) -> &Uuid {
        &self.uuid
    }

    pub fn profile_full(&self) -> JuizResult<Value> {
        juiz_borrow(&self.broker_proxy)?.profile_full()
    }

    pub fn subsystems(&self) -> JuizResult<Value> {
        let prof = self.profile_full()?;
        // 相手から受け取った profile なので、形が違っても panic せずに空として扱う (issue #745)
        let r = match prof.as_object().and_then(|o| o.get("subsystems")) {
            Some(obj) => match obj.as_array() {
                Some(v) => v.clone(),
                None => {
                    log::error!("profile of subsystem is not array type.");
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        Ok(jvalue!(r))
    }
}
