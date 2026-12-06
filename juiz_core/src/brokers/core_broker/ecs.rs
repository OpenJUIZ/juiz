//! ExecutionContext の API (issue #749 で core_broker.rs から分けた)

use super::*;

impl ExecutionContextBrokerProxy for CoreBroker {
    fn ec_list(&self, recursive: bool) -> JuizResult<Value> {
        let mut ids = self.worker().store().ecs.list_ids()?;
        let ids_arr = get_array_mut(&mut ids)?;
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                ids_arr.extend(Self::list_from(ssp, &next_via, "ec_list", |p| {
                    Ok(get_array(&p.ec_list(recursive)?)?.clone())
                }));
            }
        }
        Ok(ids)
    }

    fn ec_profile(&self, id: &Identifier) -> JuizResult<Value> {
        self.worker().store().ecs.profile(id)
    }

    fn ec_get_state(&self, id: &Identifier) -> JuizResult<Value> {
        self.worker().store().ecs.state(id)
    }

    fn ec_start(&mut self, id: &Identifier) -> JuizResult<Value> {
        self.worker().store().ecs.start(id)
    }

    fn ec_stop(&mut self, id: &Identifier) -> JuizResult<Value> {
        self.worker().store().ecs.stop(id)
    }

    fn ec_create(&mut self, manifest: &Value) -> JuizResult<Value> {
        let ec = self.worker_mut().create_ec_ref(manifest.clone())?;
        let profile = juiz_lock(&ec)?.profile_full();
        profile
    }

    fn ec_destroy(&mut self, identifier: &Identifier) -> JuizResult<Value> {
        log::trace!("【呼出】ec_destroy({identifier})");
        self.worker_mut().store_mut().ecs.destroy(identifier)
    }
}
