//! Process・ContainerProcess の API (issue #749 で core_broker.rs から分けた)
//!
//! 手元のもの (ID のブローカーが `core`) は登録所から、ほかの System のものは Proxy で扱う。

use super::*;

/// Process の登録所か ContainerProcess の登録所か
#[derive(Clone, Copy)]
enum Kind {
    Process,
    ContainerProcess,
}

impl CoreBroker {
    /// 手元の Process / ContainerProcess
    fn local_process(&self, kind: Kind, id: &ProcessIdentifier) -> JuizResult<ProcessPtr> {
        let store = self.worker().store();
        match kind {
            Kind::Process => store.processes.get_by_id(id),
            Kind::ContainerProcess => store.container_processes.get_by_id(id),
        }
    }

    /// 別の System との接続の、手元の端。接続の API (push_by・is_updated・pull) には
    /// ContainerProcess 宛ても届く (issue #775)
    pub(crate) fn connected_process(&self, id: &ProcessIdentifier) -> JuizResult<ProcessPtr> {
        let kind = if id.class_name == "container_process" {
            Kind::ContainerProcess
        } else {
            Kind::Process
        };
        self.local_process(kind, id)
    }

    /// 呼び出す相手と、手元のものか。手元のものだけ呼び出し時の型検査をする
    fn call_target(&self, kind: Kind, id: &ProcessIdentifier) -> JuizResult<(ProcessPtr, bool)> {
        if id.broker_type_name == "core" {
            Ok((self.local_process(kind, id)?, true))
        } else {
            Ok((
                self.worker().process_proxy(id, true)?,
                false,
            ))
        }
    }

    fn call_process(
        &self,
        kind: Kind,
        id: &ProcessIdentifier,
        args: CapsuleMap,
        partial: bool,
    ) -> JuizResult<CapsulePtr> {
        let (p, local) = self.call_target(kind, id)?;
        if local {
            // 型検査は渡された引数だけ。補う値は p_apply・push のときに検査済み
            self.check_call_types(&p, &args)?;
        }
        let guard = p.lock()?;
        if partial {
            guard.call_partial(args)
        } else {
            guard.call(args)
        }
    }

    fn execute_process(&self, kind: Kind, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        let (p, _) = self.call_target(kind, id)?;
        let result = p.lock()?.execute();
        result
    }

    fn p_apply_process(
        &self,
        kind: Kind,
        id: &ProcessIdentifier,
        arg_name: &str,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        let p = self.local_process(kind, id)?;
        self.check_p_apply_type(&p, arg_name, &value)?;
        // 読み出しロックで受ける。System をまたぐ apply の輪でも止まらないようにするため
        // (docs/spec/conditional-dataflow.md §3.2)
        let result = p.lock()?.apply_by(arg_name, value);
        result
    }

    fn process_openapi(&self, kind: Kind, id: &ProcessIdentifier) -> JuizResult<Value> {
        let result = self.local_process(kind, id)?.lock_mut()?.openapi_spec();
        result
    }
}

/// 結果をログに残す (完了は trace、失敗は error)
fn logged<T>(what: &str, id: &dyn std::fmt::Display, result: JuizResult<T>) -> JuizResult<T> {
    match &result {
        Ok(_) => log::trace!("【完了】{what}({id})"),
        Err(e) => log::error!("【エラー】{what}({id})。エラーは ({e})"),
    }
    result
}

impl ProcessBrokerProxy for CoreBroker {
    fn process_call_partial(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】process_call_partial({id:}, {args})");
        self.call_process(Kind::Process, id, args, true)
    }

    fn process_call(&self, id: &ProcessIdentifier, args: CapsuleMap) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】process_call({id:}, {args})");
        self.call_process(Kind::Process, id, args, false)
    }

    fn process_execute(&self, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】process_execute({id:})");
        self.execute_process(Kind::Process, id)
    }

    fn process_profile(&self, id: &ProcessIdentifier) -> JuizResult<ProcessProfile> {
        let p = self.local_process(Kind::Process, id)?;
        let profile = p.lock()?.profile();
        profile
    }

    fn process_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ProcessIdentifier>> {
        log::trace!("【呼出】process_list({recursive})");
        let mut ids = self.worker().store().processes_id();
        log::debug!("【process_list】ローカルなStoreにあるProcessは{ids:?}");
        if !recursive {
            return Ok(ids);
        }

        // マスターシステムもたどる。通ってきた System へは戻らない (issue #559)
        for (ssp, next_via) in self.list_walk_targets()?.iter() {
            log::debug!("【process_list】つながった System({ssp:})にあるprocessも調べます。");
            let plist = Self::list_from(ssp, &next_via, "process_list", |bp| {
                let mut ids = bp.process_list(recursive, None)?;
                // つながった System のものは、その System へのブローカーを指す識別子にする
                for id in ids.iter_mut() {
                    id.broker_name = bp.name().to_owned();
                    id.broker_type_name = bp.type_name().to_owned();
                }
                Ok(ids)
            });
            log::debug!("【process_list】Subsystem({ssp:})にあるprocessは{plist:?}");
            ids.extend(plist);
        }
        Ok(ids)
    }

    fn process_push_by(
        &self,
        id: &ProcessIdentifier,
        arg_name: String,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        let p = self.connected_process(id)?;
        let result = p.lock()?.push_by(arg_name.as_str(), value);
        result
    }

    fn process_is_updated(&self, id: &ProcessIdentifier) -> JuizResult<bool> {
        let p = self.connected_process(id)?;
        let result = p.lock()?.is_updated();
        result
    }

    fn process_pull(&self, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        let p = self.connected_process(id)?;
        let result = p.lock()?.invoke();
        result
    }

    fn process_try_connect_to(
        &mut self,
        connection_manifest_ref: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!(
            "【呼出】process_try_connect_to({})",
            connection_manifest_ref
        );
        let mut connection_manifest = connection_manifest_ref.clone();
        connection_manifest.source_process_id.broker_type_name = "core".to_owned();
        connection_manifest.source_process_id.broker_name = "core".to_owned();
        if let Some(uuid) = connection_manifest.requester_system.take() {
            self.localize_requester_end(&mut connection_manifest.destination_process_id, &uuid)?;
        }
        let destination_process = self
            .worker_mut()
            .any_process_proxy(&connection_manifest.destination_process_id, true)?;
        Ok(self
            .worker_mut()
            .any_process_proxy(&connection_manifest.source_process_id, true)?
            .lock_mut()?
            .try_connect_to(destination_process, &connection_manifest)
            .and_then(|v| {
                log::trace!(
                    "【完了】process_try_connect_to({})",
                    connection_manifest_ref
                );
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【エラー】process_try_connect_to({})。エラーは ({e})",
                    connection_manifest_ref
                );
                Err(e)
            })?
            .into())
    }

    fn process_notify_connected_from(
        &mut self,
        connection_manifest_ref: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!("【呼出】process_notify_connected_from({connection_manifest_ref})");
        // この要求は destination を持つ System に届く (try_connect_to が source を core にするのと対)。
        // ブローカー付きの ID のままだと自分自身への Proxy を作って自分に要求を送り直し、
        // 処理中の要求の応答を待って止まる (issue #756)
        let mut connection_manifest = connection_manifest_ref.clone();
        connection_manifest.destination_process_id.broker_type_name = "core".to_owned();
        connection_manifest.destination_process_id.broker_name = "core".to_owned();
        if let Some(uuid) = connection_manifest.requester_system.take() {
            self.localize_requester_end(&mut connection_manifest.source_process_id, &uuid)?;
        }
        let source_process = self.worker_mut().any_process_proxy(&connection_manifest.source_process_id, true).or_else(|e|{
            log::error!("【process_notify_connected_from】any_process_proxy(source={:})が失敗しました。エラー({e})", connection_manifest.source_process_id);
            Err(e)
        })?; //self.store().processes.get(source_process_id)?;
        Ok(self.worker_mut().any_process_proxy(&connection_manifest.destination_process_id, true).or_else(|e|{
            log::error!("【process_notify_connected_from】any_process_proxy(destination={:})が失敗しました。エラー({e})", connection_manifest.destination_process_id);
            Err(e)
        })?
            .lock_mut()?.notify_connected_from(source_process, &connection_manifest).and_then(|v| {
            log::trace!("【完了】process_notify_connected_from({})", connection_manifest_ref);
            Ok(v)
        }).or_else(|e| {
            log::error!("【エラー】process_notify_connected_from({})。エラーは ({e})", connection_manifest_ref);
            Err(e)
        })?.into())
    }

    fn process_p_apply(
        &mut self,
        id: &ProcessIdentifier,
        arg_name: &str,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        self.p_apply_process(Kind::Process, id, arg_name, value)
    }

    fn process_create(&mut self, manifest: &ProcessManifest) -> JuizResult<ProcessProfile> {
        log::trace!("【呼出】process_create({})", manifest);
        let p = logged(
            "process_create",
            manifest,
            self.worker_mut().create_process(manifest),
        )?;
        let profile = p.lock()?.profile();
        profile
    }

    fn process_destroy(&mut self, identifier: &ProcessIdentifier) -> JuizResult<ProcessProfile> {
        log::trace!("【呼出】process_destroy({})", identifier);
        let p = self.worker_mut().destroy_process(identifier)?;
        let mut p = p.lock_mut()?;
        let prof = p.profile()?;
        p.purge()?;
        log::trace!("【完了】process_destroy({})", identifier);
        Ok(prof)
    }

    fn process_openapi_spec(&self, identifier: &ProcessIdentifier) -> JuizResult<Value> {
        log::trace!("【呼出】process_openapi_spec({})", identifier);
        logged(
            "process_openapi_spec",
            identifier,
            self.process_openapi(Kind::Process, identifier),
        )
    }
}

impl ContainerProcessBrokerProxy for CoreBroker {
    fn container_process_profile(&self, id: &ProcessIdentifier) -> JuizResult<ProcessProfile> {
        let p = self.local_process(Kind::ContainerProcess, id)?;
        let profile = p.lock()?.profile();
        profile
    }

    fn container_process_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ProcessIdentifier>> {
        let mut ids = self.worker().store().container_processes_id();
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                // 副系のものは、副系へのブローカーを指す識別子にする (process_list と同じ。issue #112)
                ids.extend(Self::list_from(
                    ssp,
                    &next_via,
                    "container_process_list",
                    |p| {
                        let mut ids = p.container_process_list(recursive, None)?;
                        for id in ids.iter_mut() {
                            id.broker_name = p.name().to_owned();
                            id.broker_type_name = p.type_name().to_owned();
                        }
                        Ok(ids)
                    },
                ));
            }
        }
        Ok(ids)
    }

    fn container_process_call(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】container_process_call(id={id:}, {args})");
        logged(
            "container_process_call",
            id,
            self.call_process(Kind::ContainerProcess, id, args, false),
        )
    }

    fn container_process_call_partial(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】container_process_call_partial(id={id:}, {args})");
        self.call_process(Kind::ContainerProcess, id, args, true)
    }

    fn container_process_execute(&self, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        logged(
            "container_process_execute",
            id,
            self.execute_process(Kind::ContainerProcess, id),
        )
    }

    fn container_process_create(
        &mut self,
        container_id: &ContainerIdentifier,
        manifest: &ProcessManifest,
    ) -> JuizResult<ProcessProfile> {
        log::trace!(
            "【呼出】container_process_create({}, {})",
            container_id,
            manifest
        );
        let container = self.worker_mut().container(container_id)?;
        let p = self
            .worker_mut()
            .create_container_process(container, manifest)?;
        let profile = p.lock()?.profile();
        profile
    }

    fn container_process_destroy(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessProfile> {
        log::trace!("【呼出】container_process_destroy({})", identifier);
        let result = self.worker_mut().destroy_container_process(identifier);
        logged("container_process_destroy", identifier, result)
    }

    fn container_process_p_apply(
        &mut self,
        id: &ProcessIdentifier,
        arg_name: &str,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        self.p_apply_process(Kind::ContainerProcess, id, arg_name, value)
    }

    fn container_process_openapi_spec(&self, identifier: &ProcessIdentifier) -> JuizResult<Value> {
        log::trace!("【呼出】container_process_openapi_spec({})", identifier);
        logged(
            "container_process_openapi_spec",
            identifier,
            self.process_openapi(Kind::ContainerProcess, identifier),
        )
    }
}
