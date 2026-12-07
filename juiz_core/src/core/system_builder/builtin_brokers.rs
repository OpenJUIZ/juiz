use juiz_sdk::anyhow::Context;

use crate::{
    brokers::{
        broker_factories_wrapper::BrokerFactoriesWrapper,
        cabi::{cabi_broker_factories, load_builtin_entry},
    },
    prelude::*,
};

/// 組み込みのブローカーのファクトリを System に登録する。System::add_builtin_* で
/// この System だけに足したものが先、register_builtin_* でプロセス全体に足したものが後 (#750)。
/// 同じ type_name のファクトリがプラグインで読み込み済み (か先に登録済み) なら、そちらを優先して登録しない。
pub(super) fn setup_builtin_broker_factories(system: &mut System) -> JuizResult<()> {
    log::trace!("system_builder::setup_builtin_broker_factories() called");
    let (factories, cabi_entries) = system.builtin_brokers();
    for (broker_factory, broker_proxy_factory) in factories {
        let bf = broker_factory(system.core_broker().clone())
            .context("creating builtin broker factory failed")?;
        let type_name = juiz_lock(&bf)?.type_name().to_string();
        if system.has_broker_factory(&type_name)? {
            log::info!("BrokerFactory(type_name={type_name:}) is already loaded. The builtin one is not used.");
            continue;
        }
        let bpf = broker_proxy_factory().context("creating builtin broker proxy factory failed")?;
        system.register_broker_factories_wrapper(BrokerFactoriesWrapper::new(None, bf, bpf)?)?;
        log::info!("BrokerFactory(type_name={type_name:}) (builtin) Loaded");
    }
    // C ABI のブローカー (docs/spec/broker-plugin-abi.md §6.4 の 2)
    for entry_fn in cabi_entries {
        let entry = load_builtin_entry(entry_fn).context("loading builtin C ABI broker failed")?;
        let type_name = entry.type_name().to_owned();
        if system.has_broker_factory(&type_name)? {
            log::info!("BrokerFactory(type_name={type_name:}) is already loaded. The builtin one is not used.");
            continue;
        }
        let (bf, bpf) = cabi_broker_factories(entry, system.core_broker().clone())?;
        system.register_broker_factories_wrapper(BrokerFactoriesWrapper::new(None, bf, bpf)?)?;
        log::info!("BrokerFactory(type_name={type_name:}) (builtin, C ABI) Loaded");
    }
    Ok(())
}
