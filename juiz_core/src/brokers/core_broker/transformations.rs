//! Transformations の API (issue #749 で core_broker.rs から分けた)

use super::*;
use crate::transformations::api_types::{AnchorUpdated, PoseListenerProfile, TransformProfile, TransformTreeNode};

/// Transformations の API (issue #370)。名前は根のネームスペースから解決する
impl TransformationsBrokerProxy for CoreBroker {
    fn container_pose_from_system(
        &self,
        identifier: &str,
        reference: &str,
        reference_system: Option<&str>,
    ) -> JuizResult<PoseStamped> {
        self.pose_across(identifier, reference, reference_system)
    }

    fn container_pose_state(
        &self,
        query: &crate::transformations::api_types::PoseStateQuery,
    ) -> JuizResult<Value> {
        self.transformations().pose_state(query, "")
    }

    fn container_set_pose_from_system(
        &self,
        identifier: &str,
        reference: &str,
        reference_system: Option<&str>,
        pose: &Pose,
    ) -> JuizResult<PoseStamped> {
        log::trace!(
            "【呼出】container_set_pose({identifier}, {reference}, {reference_system:?}, {pose:?})"
        );
        self.set_pose_across(identifier, reference, reference_system, pose)
    }

    fn transform_list(&self) -> JuizResult<Vec<String>> {
        self.transformations().transform_list()
    }

    fn transform_profile_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
    ) -> JuizResult<TransformProfile> {
        self.with_transform(
            identifier,
            source_system,
            |t, id| t.transform_profile(id),
            |bp, id, uuid| bp.transform_profile_from_system(id, Some(uuid)),
        )
    }

    fn transform_create(&self, manifest: &TransformManifest) -> JuizResult<TransformProfile> {
        log::trace!("【呼出】transform_create({manifest:?})");
        self.transform_create_in(manifest, "")
    }

    fn transform_update_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
        translation: Option<Vector3>,
        rotation: Option<Quaternion>,
    ) -> JuizResult<TransformProfile> {
        log::trace!("【呼出】transform_update({identifier}, {source_system:?}, {translation:?}, {rotation:?})");
        self.with_transform(
            identifier,
            source_system,
            |t, id| t.update_transform(id, translation, rotation),
            |bp, id, uuid| bp.transform_update_from_system(id, Some(uuid), translation, rotation),
        )
    }

    fn transform_destroy_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
    ) -> JuizResult<TransformProfile> {
        log::trace!("【呼出】transform_destroy({identifier}, {source_system:?})");
        self.with_transform(
            identifier,
            source_system,
            |t, id| t.destroy_transform(id),
            |bp, id, uuid| bp.transform_destroy_from_system(id, Some(uuid)),
        )
    }

    fn anchor_list(&self) -> JuizResult<Vec<String>> {
        self.transformations().anchor_list()
    }

    fn anchor_update(&self, identifier: &str) -> JuizResult<AnchorUpdated> {
        self.transformations().update_anchor(identifier, "")
    }

    fn transformations_tree(&self, anchor: &str) -> JuizResult<TransformTreeNode> {
        // 別 System の Anchor なら、その System に回す (§19.15、issue #567)
        self.tree_across(anchor)
    }

    fn pose_listener_list(&self) -> JuizResult<Vec<String>> {
        self.transformations().pose_listener_list()
    }

    fn pose_listener_profile(&self, identifier: &str) -> JuizResult<PoseListenerProfile> {
        self.transformations().pose_listener_profile(identifier)
    }

    fn pose_listener_create(&mut self, manifest: &PoseListenerManifest) -> JuizResult<PoseListenerProfile> {
        log::trace!("【呼出】pose_listener_create({manifest:?})");
        self.worker_mut().create_pose_listener(manifest.clone(), "")
    }

    fn pose_listener_destroy(&self, identifier: &str) -> JuizResult<PoseListenerProfile> {
        log::trace!("【呼出】pose_listener_destroy({identifier})");
        self.transformations().destroy_pose_listener(identifier)
    }
}
