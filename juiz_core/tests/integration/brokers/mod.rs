//! ブローカー(core・local・HTTP・IPC・メッセンジャー系)越しの統合テスト

pub(crate) mod broker_api;
mod core_api;
mod http_api;
mod http_bad_input;
mod http_concurrency;
mod http_image;
mod http_router;
#[cfg(feature = "otel")]
pub(crate) mod http_telemetry;
#[cfg(feature = "otel")]
mod ipc_telemetry;
#[cfg(feature = "ipc-broker")]
pub(crate) mod ipc_api;
#[cfg(feature = "ipc-broker")]
mod ipc_shared_memory;
mod local_api;
mod messenger_proxy;
mod namespace;
mod port_fallback;
mod profile_alias;
mod viewer_api;
mod webui;
mod wire_format;
