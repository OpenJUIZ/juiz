//! プロセスやコンテナのバイナリの機能記述 (マニフェスト) に関する機能パッケージ
//!

mod process_manifest;
mod process_profile;

mod container_manifest;
mod container_profile;
mod model_manifest;

mod argument_manifest;
mod argument_profile;
mod argument_type;

mod manifest_description;
// pub mod container_process_manifest;
mod broker_identifier;
mod broker_manifest;
mod broker_profile;
mod component_manifest;
mod composite_manifest;
mod container_identifier;
mod output_manifest;
mod topic_manifest;
mod topic_profile;
mod transformations_manifest;

pub use argument_manifest::ArgumentManifest;
pub use argument_profile::ArgumentProfile;
pub use argument_type::ArgumentType;
pub use broker_identifier::{parse_broker_identifier, BrokerIdentifier};
pub use broker_manifest::BrokerManifest;
pub use broker_profile::BrokerProfile;
pub use component_manifest::ComponentManifest;
pub use composite_manifest::{
    match_case_path, match_default_path, match_on_path, CompositeArgument, CompositeCase,
    CompositeManifest, CompositeMatch, CompositeNode, CompositeRoot, CompositeScope,
    CompositeTyping, Composition, ExposeSpec, ExprSchema,
    COMPOSITE_CONTAINER_PROCESS_FACTORY_NAME, COMPOSITE_CONTAINER_TYPE_NAME,
    COMPOSITE_PROCESS_FACTORY_NAME, COMPOSITE_ROOT_PATH, MIXED_LANGUAGE,
};
pub use container_identifier::ContainerIdentifier;
pub use container_manifest::ContainerManifest;
pub use container_profile::ContainerProfile;
pub use manifest_description::Description;
pub use model_manifest::{ModelFormat, ModelManifest};
#[allow(deprecated)]
pub use output_manifest::{
    OutputManifest, OutputProfile, PrimitiveManifest, PrimitiveProfile, StructManifest,
    StructProfile,
};
pub use process_manifest::{ProcessManifest, RunOn};
pub use process_profile::ProcessProfile;
pub use topic_manifest::TopicManifest;
pub use topic_profile::TopicProfile;
pub use transformations_manifest::{
    is_anchor_type_name, is_builtin_container_type_name, pose_listener_identifier,
    transform_identifier, AnchorKind, AnchorManifest, PoseListenerManifest, TransformManifest,
    DEFAULT_ANCHOR_RATE, DEFAULT_REMOTE_RATE, DEFAULT_REMOTE_TIMEOUT, FRAME_TYPE_NAME,
    PERIODIC_ANCHOR_TYPE_NAME, STATIC_ANCHOR_TYPE_NAME,
};
