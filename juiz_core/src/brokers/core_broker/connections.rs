//! 接続の API (issue #749 で core_broker.rs から分けた)

use super::*;

impl ConnectionBrokerProxy for CoreBroker {
    fn connection_list(&self, recursive: bool) -> JuizResult<Vec<ConnectionIdentifier>> {
        log::trace!("connection_list(recursive={recursive}) called");
        let cons = self.worker().connection_profile_list()?;
        let mut ids_arr: Vec<ConnectionIdentifier> = cons
            .into_iter()
            .map(|con_prof| -> ConnectionIdentifier {
                Into::<ConnectionIdentifier>::into(con_prof)
            })
            .collect();
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                ids_arr.extend(Self::list_from(ssp, &next_via, "connection_list", |p| {
                    p.connection_list(recursive)
                }));
            }
        }
        Ok(ids_arr)
    }

    fn connection_profile(&self, id: &ConnectionIdentifier) -> JuizResult<ConnectionProfile> {
        self.worker().connection_profile(id, true)
    }

    fn connection_create(
        &mut self,
        manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("CoreBroker::connection_create({manifest}) called");
        self.worker_mut().create_connection(manifest)
    }

    fn connection_destroy(&mut self, id: &ConnectionIdentifier) -> JuizResult<ConnectionProfile> {
        self.worker_mut().destroy_connection(id)
    }
}
