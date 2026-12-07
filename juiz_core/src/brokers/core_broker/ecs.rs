//! ExecutionContext の API (issue #749 で core_broker.rs から分けた)

use super::*;
use crate::ecs::{ExecutionContextManifest, ExecutionContextProfile, ExecutionContextState};

impl ExecutionContextBrokerProxy for CoreBroker {
    fn ec_list(&self, recursive: bool) -> JuizResult<Vec<Identifier>> {
        let ids = self.worker().store().ecs.list_ids()?;
        let mut ids: Vec<Identifier> = serde_json::from_value(ids)?;
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                ids.extend(Self::list_from(ssp, &next_via, "ec_list", |p| {
                    p.ec_list(recursive)
                }));
            }
        }
        Ok(ids)
    }

    fn ec_profile(&self, id: &Identifier) -> JuizResult<ExecutionContextProfile> {
        self.worker().store().ecs.profile(id)
    }

    fn ec_get_state(&self, id: &Identifier) -> JuizResult<ExecutionContextState> {
        self.worker().store().ecs.state(id)
    }

    fn ec_start(&mut self, id: &Identifier) -> JuizResult<()> {
        self.worker().store().ecs.start(id)
    }

    fn ec_stop(&mut self, id: &Identifier) -> JuizResult<()> {
        self.worker().store().ecs.stop(id)
    }

    fn ec_create(&mut self, manifest: &ExecutionContextManifest) -> JuizResult<ExecutionContextProfile> {
        let ec = self.worker_mut().create_ec(manifest)?;
        let profile = juiz_lock(&ec)?.profile_full()?;
        profile.try_into()
    }

    fn ec_destroy(&mut self, identifier: &Identifier) -> JuizResult<ExecutionContextProfile> {
        log::trace!("【呼出】ec_destroy({identifier})");
        self.worker_mut().store_mut().ecs.destroy(identifier)
    }
}
