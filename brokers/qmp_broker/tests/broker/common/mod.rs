//! qmp ブローカーのテストで共通に使うもの
//!
//! 確認の中身はブローカー共通のスイート juiz_broker_suite にある (issue #522)。
//! ここでは qmp を [`QMP`] として渡す。
#![allow(dead_code, unused_imports)]

pub use juiz_broker_suite::fixture::target_dir;
pub use juiz_broker_suite::remote::{self, RemoteBroker};

/// 組み込みにする (rlib としてリンクした入口を登録する、docs/spec/broker-plugin-abi.md §6.4 の 2)。
/// juiz_app の feature qmp-broker と同じ
pub fn register() {
    juiz_core::register_builtin_cabi_broker(qmp_broker::broker_entry);
}

pub const QMP: RemoteBroker = RemoteBroker {
    type_name: "qmp",
    plugin_name: "qmp_broker",
    port_offset: 0,
    register,
    new_crud_proxy: |manifest| {
        Ok(Box::new(juiz_core::cabi::CabiBrokerProxy::from_entry_fn(
            qmp_broker::broker_entry,
            manifest,
        )?))
    },
    address: juiz_broker_suite::remote::host_port,
};
