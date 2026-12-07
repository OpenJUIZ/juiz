//! juizを使ったアプリケーション開発のための機能パッケージ。機能要素を開発するだけなら`juiz_sdk`で済む。
//!

mod core;
// JuizObject・ObjectCore (0.11 までは juiz_sdk::object、issue #753)
mod object;
mod plugin;

mod brokers;
mod connections;
mod containers;
mod ecs;
mod processes;
mod topics;
/// Transformations (Container の位置姿勢と座標変換) の登録所と Anchor (docs/spec/transformations.md)
/// Container の 3D モデル (docs/spec/container-model.md、issue #381)
pub mod models;
/// ネーミングサービス: 名前から System のブローカーの接続先を引く (docs/spec/naming.md)
pub mod naming;
// OpenTelemetry の薄い口 (docs/spec/telemetry.md §3.2、feature otel)
pub mod telemetry;
pub mod transformations;

pub mod types;

/// テストの道具 (System の組み立て・ポート 0・条件が成り立つまで待つ、feature `testing`、#750)
#[cfg(feature = "testing")]
pub mod testing;

pub mod prelude;

pub use brokers::{
    create_broker_factory_impl, create_broker_proxy_factory_impl, CRUDBroker, CRUDBrokerRunner,
};
pub use brokers::builtin_broker_factories::{
    register_builtin_broker_factory, register_builtin_cabi_broker, BrokerFactoryFunction,
    BrokerProxyFactoryFunction,
};
pub use brokers::{localize_identifier, CRUDBrokerProxy, CRUDBrokerProxyAdapter};

/// 古い名前。[`CRUDBrokerRunner`] を使う (リファクタリング Step 8、issue #751)
#[deprecated(since = "0.11.0", note = "use CRUDBrokerRunner")]
pub type CRUDBrokerHolder<F, Fut> = CRUDBrokerRunner<F, Fut>;
/// 古い名前。[`CRUDBrokerProxyAdapter`] を使う (リファクタリング Step 8、issue #751)
#[deprecated(since = "0.11.0", note = "use CRUDBrokerProxyAdapter")]
pub type CRUDBrokerProxyHolder = CRUDBrokerProxyAdapter;
/// HTTP ブローカーの CRUD の BrokerProxy。C ABI の [`cabi::CabiBrokerProxy`] と同じく、
/// [`CRUDBrokerProxyAdapter`] に包む前の形で使う (ワイヤ形式のゴールデンテスト、issue #743)
pub use brokers::http::http_broker_proxy::HTTPBrokerProxy;
/// 生バイトのフレーム形式 (docs/spec/large-data.md §3)。qmp ブローカーも使う
pub use brokers::frame;
/// C ABI のブローカーのホスト側 (docs/spec/broker-plugin-abi.md §6)
pub use brokers::cabi;
/// ブローカーの C ABI のホスト側の道具 (表の読み込み・Read/Write への変換・試験用のループバック)。
/// 0.11 までは juiz_sdk::broker_cabi::host (issue #753)
pub use brokers::cabi_host;
/// 置き場所に入れた C ABI のブローカー (docs/spec/broker-plugin-abi.md §10、`juiz broker`)
pub use brokers::installed;
/// ブローカーの待ち受けポートが使用中のときの扱い (docs/spec/app-package.md §16)。qmp ブローカーも使う
pub use brokers::port_policy;
/// IPC ブローカー (docs/spec/ipc-broker.md、feature "ipc-broker")
#[cfg(feature = "ipc-broker")]
pub use brokers::ipc;
pub use core::{
    ExecutionContextConfig, SubsystemCheckFunctionType, SystemConfig, SystemStore, SystemStorePtr,
};
// conf の plugins の path の {target} 置換とその置き換え先 (docs/spec/app-package.md §5、#284)
pub use plugin::{load_component_manifest_file, replace_target_in_plugin_paths, HOST_TARGET};
pub use plugin::{rust_cabi_native_encode_count, RustCabiNative};
// このホストが読める Rust のプラグインの C ABI の版 (docs/spec/rust-plugin-abi.md §9.2、.juizapp の検査に使う #332)
pub use plugin::SUPPORTED_ABI_VERSIONS as RUST_PLUGIN_ABI_VERSIONS;
// juiz run が使う、埋め込みの Python の確認 (docs/spec/app-package.md §9、#285)
pub use plugin::{python_check, PythonCheck, PYTHON_ENABLED};
pub use ecs::{
    ExecutionContext, ExecutionContextCore, ExecutionContextFactory, ExecutionContextManifest,
    ExecutionContextProfile, ExecutionContextState,
};

// Re export

pub use futures;
pub use juiz_sdk::anyhow;
pub use juiz_sdk::env_logger;
pub use juiz_sdk::log;
pub use juiz_sdk::utils;
pub use tokio;
