use std::fmt::Display;
use std::sync::{Arc, RwLock};

use juiz_sdk::manifests::ContainerIdentifier;

use crate::brokers::unsupported_by_proxy;
use crate::prelude::*;

pub struct ContainerProxy {
    broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
    identifier: ContainerIdentifier,
    class_name_str: String,
    /// 別 System の Container。システムをまたぐ Transformations は対象外 (spec §15) なので、
    /// 登録所につながらない口を持つだけ
    pose: juiz_sdk::transformations::ContainerPoseHandle,
}

impl std::fmt::Debug for ContainerProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContainerProxy")
            .field("broker_proxy", &"dyn BrokerProxy".to_owned())
            .field("identifier", &self.identifier)
            .field("class_name_str", &self.class_name_str)
            .finish()
    }
}

impl ContainerProxy {
    pub fn new(
        class_name: JuizObjectClass,
        identifier: ContainerIdentifier,
        broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
    ) -> JuizResult<Self> {
        log::trace!("ContainerProxy::new({class_name:?}, {identifier}, broker_proxy) called");
        let class_name_str = "container";
        Ok(ContainerProxy {
            broker_proxy,
            pose: juiz_sdk::transformations::ContainerPoseHandle::new(identifier.clone()),
            identifier,
            class_name_str: class_name_str.to_owned(),
        })
    }
}

impl Display for ContainerProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ContainerProxy({})", self.identifier)
    }
}

impl Container for ContainerProxy {
    // 別 System の Container の ContainerProcess は、その System の登録所にある。
    // ここからは持てないので、見つからない・使えない扱いにする (issue #745)
    fn process(&self, _name_or_id: &String) -> Option<ProcessPtr> {
        None
    }

    fn purge_process(&mut self, _name_or_id: &String) -> JuizResult<()> {
        Err(unsupported_by_proxy("ContainerProxy::purge_process"))
    }

    fn clear(&mut self) -> JuizResult<()> {
        Err(unsupported_by_proxy("ContainerProxy::clear"))
    }

    fn processes(&self) -> Vec<ProcessPtr> {
        Vec::new()
    }

    fn register_process(&mut self, _p: ProcessPtr) -> JuizResult<ProcessPtr> {
        Err(unsupported_by_proxy("ContainerProxy::register_process"))
    }

    fn identifier(&self) -> ContainerIdentifier {
        self.identifier.clone()
    }

    fn pose_handle(&self) -> juiz_sdk::transformations::ContainerPoseHandle {
        self.pose.clone()
    }

    /// 相手のブローカーから profile を取る (`juiz container list --long` / `info` で使う、issue #170)
    fn profile(&self) -> JuizResult<juiz_sdk::manifests::ContainerProfile> {
        log::trace!("ContainerProxy({})::profile() called", self.identifier);
        juiz_borrow(&self.broker_proxy)?.container_profile(&self.identifier)
    }
}
