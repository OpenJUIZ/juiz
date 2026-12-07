//! Transformations の Pose 通知 (issue #749 で core_worker.rs から分けた)

use juiz_sdk::anyhow::{anyhow, Context};
use juiz_sdk::manifests::PoseListenerManifest;
use juiz_sdk::identifier::ProcessIdentifier;

use super::CoreWorker;
use crate::prelude::*;

/// Transformations の Pose 通知 (docs/spec/transformations.md §8.3)
impl CoreWorker {
    /// Pose 通知を登録する。Process は ID か名前 (`namespace` から解決)。
    /// 引数 `arg` は Process の引数が 1 つなら省略でき、型は `juiz_std.geometry.PoseStamped` か any でなければエラー
    pub fn create_pose_listener(
        &mut self,
        manifest: PoseListenerManifest,
        namespace: &str,
    ) -> JuizResult<crate::transformations::api_types::PoseListenerProfile> {
        let listener_error = |message: String| anyhow!(JuizError::PoseListenerError { message });
        let manifest = manifest.validated()?;
        let process = self
            .resolve_listener_process(&manifest.process, namespace)
            .with_context(|| format!("resolving process of pose listener ({manifest:?})"))?;
        let profile = process.lock()?.profile()?;
        let arg = match &manifest.arg {
            Some(a) => {
                if !profile.arguments.iter().any(|p| &p.name == a) {
                    return Err(listener_error(format!(
                        "Process ({}) does not have argument '{a}'.",
                        process.identifier()
                    )));
                }
                a.clone()
            }
            None => match profile.arguments.as_slice() {
                [only] => only.name.clone(),
                _ => {
                    return Err(listener_error(format!(
                        "'arg' is required because Process ({}) has {} arguments.",
                        process.identifier(),
                        profile.arguments.len()
                    )))
                }
            },
        };
        if let Some(schema) = crate::types::argument_schema(&profile, &arg) {
            if schema.name != POSE_STAMPED_TYPE_NAME
                && schema.name != juiz_sdk::types::ANY_FULL_NAME
            {
                return Err(listener_error(format!(
                    "argument '{arg}' of Process ({}) must be {POSE_STAMPED_TYPE_NAME}, but {}.",
                    process.identifier(),
                    schema.name
                )));
            }
        }
        self.store().transformations.add_listener(
            &manifest.container,
            process,
            &arg,
            manifest.reference.as_deref(),
            manifest.on_update,
            manifest.initial,
            namespace,
        )
    }

    /// Pose 通知で呼ぶ Process を探す。ID (別 System の Process も可) か、Process・ContainerProcess の名前
    fn resolve_listener_process(
        &mut self,
        reference: &str,
        namespace: &str,
    ) -> JuizResult<ProcessPtr> {
        if reference.contains("://") {
            let id = ProcessIdentifier::try_from(reference)?;
            return if id.broker_type_name == "core" {
                self.any_process(&id, false)
            } else {
                self.any_process_proxy(&id, true)
            };
        }
        let (path, type_name) = match reference.split_once("::") {
            Some((p, t)) => (p, Some(t)),
            None => (reference, None),
        };
        let full = juiz_sdk::identifier::resolve_topic_name(namespace, path)?;
        let (ns, name) = juiz_sdk::identifier::split_namespace(&full);
        let store = self.store();
        let found = store
            .processes
            .objects()
            .values()
            .chain(store.container_processes.objects().values())
            .filter(|p| {
                let id = p.identifier();
                id.namespace == ns
                    && id.name == name
                    && type_name.map_or(true, |t| id.type_name == t)
            })
            .cloned()
            .collect::<Vec<ProcessPtr>>();
        match found.len() {
            0 => Err(anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: reference.to_owned()
            })),
            1 => Ok(found.into_iter().next().unwrap()),
            _ => Err(anyhow!(JuizError::InvalidValueError {
                message: format!(
                    "Process name '{reference}' is ambiguous. Use the identifier instead."
                ),
            })),
        }
    }
}

/// Pose 通知で渡す値の型 (docs/spec/transformations.md §8.3)
const POSE_STAMPED_TYPE_NAME: &str = "juiz_std.geometry.PoseStamped";
