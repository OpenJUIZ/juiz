//! Container の API (issue #749 で core_broker.rs から分けた)

use super::*;

impl ContainerBrokerProxy for CoreBroker {
    fn container_profile(&self, id: &ContainerIdentifier) -> JuizResult<ContainerProfile> {
        let store = self.worker().store();
        let container = store.containers.get(&id.to_string())?;
        let mut profile = store.container_profile(&container)?;
        // 写しを取りに来ている別 System (transformations.md §19.10)
        profile.remote_children = self.transformations().remote_children(&id.to_string())?;
        // 3D モデルのモデル情報。無ければ null (container-model.md §6.1・§7)
        profile.model = store.models.info(&container.identifier().to_string())?;
        Ok(profile)
    }

    fn container_model_info(&self, identifier: &str) -> JuizResult<Value> {
        self.container_model_info_impl(identifier)
    }

    fn container_model(&self, identifier: &str) -> JuizResult<Value> {
        self.container_model_json(identifier)
    }

    fn container_set_model(&self, identifier: &str, model: &Value) -> JuizResult<Value> {
        self.container_set_model_impl(identifier, model)
    }

    fn container_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ContainerIdentifier>> {
        log::trace!(
            "【呼出】container_list({}, caller={:?})",
            recursive,
            _caller_broker_profile
        );
        let mut ids = self
            .worker()
            .store()
            .containers
            .objects()
            .iter()
            .map(|(_k, c)| c.identifier())
            .collect::<Vec<ContainerIdentifier>>();
        if recursive {
            // マスターシステムもたどる (issue #559)
            for (ssp, next_via) in self.list_walk_targets()?.iter() {
                // 副系のものは、副系へのブローカーを指す識別子にする (process_list と同じ。issue #112)
                ids.extend(Self::list_from(ssp, &next_via, "container_list", |p| {
                    let mut ids = p.container_list(recursive, None)?;
                    for id in ids.iter_mut() {
                        id.broker_name = p.name().to_owned();
                        id.broker_type_name = p.type_name().to_owned();
                    }
                    Ok(ids)
                }));
            }
        }
        Ok(ids)
    }

    fn container_create(
        &mut self,
        manifest: &ContainerManifest,
        args: CapsuleMap,
    ) -> JuizResult<ContainerProfile> {
        log::trace!("【呼出】container_create({}, {})", manifest, args);
        // model は conf でだけ書ける (docs/spec/container-model.md §5.5)
        if manifest.model.is_some() || args.get("model").is_ok() {
            crate::models::reject_model_from_api(&jvalue!({"model": true}))?;
        }
        let type_name: String = manifest.type_name.clone(); // manifest.get("type_name")?.try_into()?;
        let name = manifest
            .name
            .clone()
            .unwrap_or_else(|| format!("{}0", type_name));
        // manifest のネームスペースと Anchor の rate も使う (args に無ければ、issue #370)
        let mut args = args;
        if !manifest.namespace.is_empty() && args.get("namespace").is_err() {
            args.insert(
                "namespace".to_owned(),
                jvalue!(manifest.namespace.clone()).into(),
            );
        }
        if let (Some(rate), Err(_)) = (manifest.rate, args.get("rate")) {
            args.insert("rate".to_owned(), jvalue!(rate).into());
        }
        self.worker_mut()
            .create_container_ref(type_name.as_str(), name.as_str(), args)
            .and_then(|v| {
                log::trace!("【完了】container_create({})", manifest);
                Ok(v)
            })
            .or_else(|e| {
                log::error!("【エラー】container_create({})", manifest);
                Err(e)
            })?
            .lock()?
            .profile()
    }

    fn container_destroy(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerProfile> {
        log::trace!("【呼出】container_destroy({})", identifier);
        self.worker_mut()
            .destroy_container_ref(identifier)
            .and_then(|v| {
                log::trace!("【完了】container_destroy({})", identifier);
                Ok(v)
            })
            .or_else(|e| {
                log::error!("【エラー】container_destroy({})", identifier);
                Err(e)
            })
    }
}
