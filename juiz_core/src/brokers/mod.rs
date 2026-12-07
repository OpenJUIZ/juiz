use juiz_sdk::prelude::JuizError;

pub mod broker;
pub mod broker_factory;
pub mod broker_factory_impl;
pub mod broker_ptr;
pub mod builtin_broker_factories;
pub mod cabi;
/// ブローカーの C ABI のホスト側の道具 (0.11 までは crate::brokers::cabi_host、issue #753)
pub mod cabi_host;
pub(crate) mod cabi_service;
mod cabi_topic;
pub mod installed;

mod core_broker;

pub mod broker_factories;
pub mod broker_proxy;
pub mod broker_proxy_factory;

pub mod crud;
pub mod frame;
pub mod http;
#[cfg(feature = "ipc-broker")]
pub mod ipc;
pub(crate) mod local;
pub mod port_policy;
pub(crate) mod walk;

/// 別 System のオブジェクトの Proxy では使えない操作のエラー。
/// トレイトで必須のメソッドだが、ブローカー越しには行えないものに使う (issue #745)
pub(crate) fn unsupported_by_proxy(what: &str) -> juiz_sdk::anyhow::Error {
    juiz_sdk::anyhow::anyhow!(JuizError::BrokerProxyRequestFunctionNameNotSupportedError {
        request_function_name: what.to_owned()
    })
}

pub use broker::Broker;
pub use broker_factory::BrokerFactory;
pub use broker_factory_impl::create_broker_factory_impl;
pub use broker_proxy::BrokerProxy;
pub use broker_proxy::{
    BrokerBrokerProxy, CompositeBrokerProxy, ConnectionBrokerProxy, ContainerBrokerProxy,
    ContainerProcessBrokerProxy, ExecutionContextBrokerProxy, ProcessBrokerProxy,
    SystemBrokerProxy, TransformationsBrokerProxy, TypeBrokerProxy,
};
pub use broker_proxy_factory::create_broker_proxy_factory_impl;
pub use broker_proxy_factory::BrokerProxyFactory;
pub use broker_ptr::BrokerPtr;
pub use crud::*;

pub use core_broker::{CoreBroker, CoreBrokerPtr};
pub(crate) use core_broker::remote_container_id;
