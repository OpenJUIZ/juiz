//! 接続の API (issue #749 で core_broker.rs から分けた)

use super::*;
use crate::connections::connection_builder::connection_builder;
use crate::core::is_cross_system;

impl CoreBrokerPtr {
    /// 接続を作る。相手の System への問い合わせは、自分のロックを外して行う (issue #159 と同じ理由、#775)
    pub fn connection_create(
        &self,
        manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("CoreBrokerPtr::connection_create({manifest}) called");
        let (source, destination, manifest) =
            self.lock_mut()?.worker_mut().prepare_connection(manifest)?;
        connection_builder::connect(source, destination, &manifest)
    }

    /// 接続を外す。系をまたぐ接続なら相手の System の側も外す。相手への問い合わせはロックを外して行う (#775)
    pub fn connection_destroy(
        &self,
        id: &ConnectionIdentifier,
        requester_system: Option<&str>,
    ) -> JuizResult<ConnectionProfile> {
        let (removed, peer) = self
            .lock_mut()?
            .destroy_local_connection(id, requester_system)?;
        finish_destroy(removed, peer)
    }
}

/// 系をまたぐ接続の、相手の System の側を外すのに使うもの
struct PeerConnection {
    broker_proxy: Arc<RwLock<dyn BrokerProxy>>,
    /// この System での ID
    id: ConnectionIdentifier,
    my_uuid: String,
    /// つながっている System の UUID
    connected: Vec<Uuid>,
}

impl PeerConnection {
    /// 相手が、つながっている System か。別の juiz コマンドがつないだ接続 (チュートリアル第 6 章) のように
    /// つながっていない相手は、回してもこちらの端を見つけられない
    fn is_connected(&self) -> JuizResult<bool> {
        let uuid = juiz_borrow(&self.broker_proxy)?.system_uuid()?;
        Ok(self.connected.contains(&parse_uuid_value(&uuid)?))
    }
}

/// 相手の System の側を外す。どちらかの側で外せれば成功とする
fn finish_destroy(
    removed: JuizResult<ConnectionProfile>,
    peer: Option<PeerConnection>,
) -> JuizResult<ConnectionProfile> {
    let Some(peer) = peer else {
        return removed;
    };
    match peer.is_connected() {
        Ok(true) => {}
        Ok(false) => {
            log::debug!("接続 ({}) の相手とはつながっていないので、手元の側だけを外します。", peer.id);
            return removed;
        }
        Err(e) => {
            log::warn!("相手の System に届かないので、接続 ({}) は手元の側だけを外します。{e}", peer.id);
            return removed;
        }
    }
    let result = juiz_write(&peer.broker_proxy)?
        .connection_destroy_from_system(&peer.id, Some(&peer.my_uuid));
    match (removed, result) {
        (Ok(profile), Ok(_)) => Ok(profile),
        (Ok(profile), Err(e)) => {
            // 相手が止まっている・もう外れているなど。手元の側は外れている
            log::warn!("相手の System の接続 ({}) を外せませんでした。{e}", peer.id);
            Ok(profile)
        }
        (Err(_), Ok(mut profile)) => {
            // 相手の System から見た ID ではなく、この System での ID で返す
            profile.source_process_id = peer.id.source_identifier;
            profile.destination_process_id = peer.id.destination_identifier;
            Ok(profile)
        }
        (Err(e), Err(peer_error)) => {
            log::debug!(
                "相手の System にも接続 ({}) はありません。{peer_error}",
                peer.id
            );
            Err(e)
        }
    }
}

impl CoreBroker {
    /// 別 System `uuid` から回された、その System の端 (`core`) を、その System へのブローカー付きの ID にする (#775)
    pub(super) fn localize_requester_end(
        &self,
        id: &mut ProcessIdentifier,
        uuid: &str,
    ) -> JuizResult<()> {
        if id.broker_type_name != "core" {
            return Ok(());
        }
        let (broker_type_name, broker_name) =
            self.find_broker_of_system(uuid)?.ok_or_else(|| {
                anyhow!(JuizError::InvalidArgumentError {
                    message: format!(
                        "can not connect to Process({id}) of System(uuid={uuid}). The System is not connected \
                         to this System (neither the mastersystem nor a subsystem)"
                    )
                })
            })?;
        id.broker_type_name = broker_type_name;
        id.broker_name = broker_name;
        Ok(())
    }

    /// 手元の側を外し、相手の System の側も外すなら相手を返す。相手には問い合わせない
    fn destroy_local_connection(
        &mut self,
        id: &ConnectionIdentifier,
        requester_system: Option<&str>,
    ) -> JuizResult<(JuizResult<ConnectionProfile>, Option<PeerConnection>)> {
        if let Some(uuid) = requester_system {
            // 回した System の端 (core) と自分の端が入れ替わった、この System での ID にする
            let mut id = id.clone();
            for end in [&mut id.source_identifier, &mut id.destination_identifier] {
                if end.broker_type_name == "core" {
                    self.localize_requester_end(end, uuid)?;
                } else {
                    end.broker_type_name = "core".to_owned();
                    end.broker_name = "core".to_owned();
                }
            }
            return Ok((self.worker_mut().destroy_connection(&id), None));
        }
        let localize = |worker: &CoreWorker, mut id: ConnectionIdentifier| {
            worker.localize_own_broker(&mut id.source_identifier);
            worker.localize_own_broker(&mut id.destination_identifier);
            id
        };
        let id = localize(self.worker(), id.clone());
        let removed = self.worker_mut().destroy_connection(&id);
        // 相手の端も core:// で届くことがある (issue #479) ので、外せたらその接続の ID を使う
        let id = match &removed {
            Ok(profile) => localize(self.worker(), profile.clone().into()),
            Err(_) => id,
        };
        if !is_cross_system(&id.source_identifier, &id.destination_identifier) {
            return Ok((removed, None));
        }
        let connected: Vec<Uuid> = self.connected_systems().map(|s| *s.uuid()).collect();
        if connected.is_empty() {
            return Ok((removed, None));
        }
        let remote = if id.source_identifier.broker_type_name == "core" {
            &id.destination_identifier
        } else {
            &id.source_identifier
        };
        let broker_proxy =
            match self
                .worker()
                .broker_proxy(&remote.broker_type_name, &remote.broker_name, true)
            {
                Ok(bp) => bp,
                Err(e) => {
                    log::warn!("相手の System ({remote}) につなげませんでした。{e}");
                    return Ok((removed, None));
                }
            };
        let my_uuid = self.worker().system_uuid().to_string();
        Ok((
            removed,
            Some(PeerConnection {
                broker_proxy,
                id,
                my_uuid,
                connected,
            }),
        ))
    }
}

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
        self.connection_destroy_from_system(id, None)
    }

    /// 自分のロックを持ったまま相手の System に問い合わせることになるので、HTTP などから呼ぶときは
    /// [`CoreBrokerPtr::connection_destroy`] を使う
    fn connection_destroy_from_system(
        &mut self,
        id: &ConnectionIdentifier,
        requester_system: Option<&str>,
    ) -> JuizResult<ConnectionProfile> {
        let (removed, peer) = self.destroy_local_connection(id, requester_system)?;
        finish_destroy(removed, peer)
    }
}
