pub mod connection_builder {
    use crate::prelude::*;

    use juiz_sdk::{
        anyhow::{anyhow, Context},
        connections::{ConnectionManifest, ConnectionProfile, ConnectionType},
        identifier::ConnectionIdentifier,
    };

    ///
    pub fn create_connection(
        system: &System,
        manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!(
            "connection_builder::create_connection(manifest={:?}) called",
            manifest
        );
        let (src, dst, manifest) = {
            let cb = system.core_broker().lock()?;
            let worker = cb.worker();
            let manifest = worker.cross_system_manifest(manifest)?;
            (
                worker.any_process(&manifest.source_process_id, true)?,
                worker.any_process(&manifest.destination_process_id, true)?,
                manifest,
            )
        };
        connect(src, dst, &manifest).context("connection_builder::connect()")
    }

    pub fn connect(
        src: ProcessPtr,
        dst: ProcessPtr,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("connection_builder::connect({connection_manifest})が呼ばれました。");
        // 知らない接続の型は、黙って何も送らない接続になってしまうのでエラーにする
        // (docs/spec/conditional-dataflow.md §7.1)
        if connection_manifest.connection_type == ConnectionType::Unknown {
            return Err(anyhow!(JuizError::ConnectionTypeError {
                type_string: connection_manifest.connection_type.to_string(),
            }));
        }
        // 出力型と引数型を比べ、互換でなければつながない (仕様 docs/spec/datatype.md §8、issue #193)
        check_connection_types(
            &src,
            &dst,
            &connection_manifest.arg_name,
            connection_manifest.case.as_deref(),
        )?;
        let mut manif_for_source = connection_manifest.clone();
        manif_for_source.source_process_id.broker_type_name = "core".to_owned();
        manif_for_source.source_process_id.broker_name = "core".to_owned();
        let mut manif_for_dest = connection_manifest.clone();
        manif_for_dest.destination_process_id.broker_type_name = "core".to_owned();
        manif_for_dest.destination_process_id.broker_name = "core".to_owned();

        let connect_source = || {
            src.lock_mut()?
                .try_connect_to(dst.clone(), &manif_for_source)
                .map_err(|e| {
                    log::error!("【connect】Process(src).try_connect_to() failed. Error({e})");
                    e
                })
        };
        let connect_destination = || {
            dst.lock_mut()?
                .notify_connected_from(src.clone(), &manif_for_dest)
                .map_err(|e| {
                    log::error!("【connect】Process(dst).notify_connected_from() failed. Error({e})");
                    e
                })
        };
        // 後の側で失敗したら先の側を外す。外すのが相手への問い合わせにならないように、
        // 片端だけが別の System にあるときは手元の側を先につなぐ (issue #775)
        let source_is_remote = connection_manifest.source_process_id.broker_type_name != "core";
        let destination_is_local =
            connection_manifest.destination_process_id.broker_type_name == "core";
        if source_is_remote && destination_is_local {
            let connected = connect_destination()?;
            connect_source().map_err(|e| {
                undo(&dst, &connected);
                e
            })?;
            Ok(connected)
        } else {
            let connected = connect_source()?;
            let result = connect_destination().map_err(|e| {
                undo(&src, &connected);
                e
            })?;
            // 相手の System から見た ID ではなく、この System の接続を返す
            Ok(if destination_is_local { result } else { connected })
        }
    }

    /// 片側だけつながった接続を外す。外せなくても、元のエラーを返せるようにログだけ出す
    fn undo(process: &ProcessPtr, connected: &ConnectionProfile) {
        let id: ConnectionIdentifier = connected.clone().into();
        match process.lock_mut().and_then(|mut p| p.disconnect(&id)) {
            Ok(_) => log::debug!("【connect】片側だけの接続 ({id}) を外しました。"),
            Err(e) => log::error!("【connect】片側だけの接続 ({id}) を外せませんでした。Error({e})"),
        }
    }

    /// source の戻り値の型 (writer) と destination の引数の型 (reader) を比べる (issue #193)。
    ///
    /// profile を取れないとき (リモートの Process が応答しないなど) は検査せず、今までどおり接続処理に任せる。
    /// `case` があれば、上流の戻り値がその枝を持つレコードの union かを確かめ、枝のレコードを writer にする
    /// (docs/spec/conditional-dataflow.md §10.4)。
    pub fn check_connection_types(
        src: &ProcessPtr,
        dst: &ProcessPtr,
        arg_name: &str,
        case: Option<&str>,
    ) -> JuizResult<()> {
        let profiles = src
            .lock()
            .and_then(|s| s.profile())
            .and_then(|s| Ok((s, dst.lock()?.profile()?)));
        let (src_profile, dst_profile) = match profiles {
            Ok(p) => p,
            Err(e) => {
                log::warn!(
                    "【connect】型検査のための profile を取れませんでした。検査を飛ばします ({e})"
                );
                return Ok(());
            }
        };
        // 戻り値が `T?` でも、値なしは送られず短絡されるので `T` として比べる
        // (docs/spec/conditional-dataflow.md §4.7)
        let writer = match case {
            Some(case) => Some(crate::types::case_writer_schema(
                src_profile.output_schema.as_ref(),
                case,
            )?),
            None => crate::types::connection_writer_schema(src_profile.output_schema.as_ref()),
        };
        crate::types::check_connectable(
            writer.as_ref(),
            crate::types::argument_schema(&dst_profile, arg_name),
        )
        .map(|_| ())
        .or_else(|e| {
            log::error!(
                "【connect】{} から {}::{arg_name} へは型が合わないので接続しません ({e})",
                src.identifier(),
                dst.identifier()
            );
            Err(e)
        })
    }
}
