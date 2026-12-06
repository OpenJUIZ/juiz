//! ブローカーの API (issue #749 で core_broker.rs から分けた)

use super::*;

impl BrokerBrokerProxy for CoreBroker {
    fn broker_list(&self, recursive: bool) -> JuizResult<Vec<String>> {
        log::trace!("【broker_list】ローカルなStoreにあるBrokerを調べます。");
        let mut ids = self.worker().store().brokers_list_ids()?;
        if recursive {
            log::trace!("【broker_list】サブシステムのBrokerも調べます。");
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                ids.extend(Self::list_from(ssp, &next_via, "broker_list", |p| {
                    p.broker_list(recursive)
                }));
            }
        } else {
            log::trace!("【broker_list】サブシステムのBrokerは調べません。");
        }
        log::trace!("【broker_list】Brokerのリストを返します。ids: {ids:?}");
        Ok(ids)
    }

    fn broker_profile(&self, id: &Identifier) -> JuizResult<BrokerProfile> {
        self.worker().store().broker_profile(id)
    }
}
