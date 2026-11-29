use juiz_sdk::anyhow::Context;
use std::sync::{Arc, Mutex};

use crate::{
    brokers::broker_factories_wrapper::BrokerFactoriesWrapper,
    brokers::CoreBrokerPtr,
    brokers::cabi::{cabi_broker_factories, BrokerEntry},
    plugin::{concat_dirname, plugin_name_to_file_name, RustPlugin, RustPluginAbi},
    prelude::*,
};

pub(super) fn setup_broker_factories(system: &mut System, manifest: &Value) -> JuizResult<()> {
    log::trace!("system_builder::setup_broker_factories() called");
    for (name, v) in get_hashmap(manifest)?.iter() {
        log::debug!("BrokerFactory (name={name:}) Loading...");
        setup_broker_factory(system, manifest, name, v)?;
        log::info!("BrokerFactory (name={name:}) Loaded");
    }
    Ok(())
}

fn setup_broker_factory(
    system: &mut System,
    manifest: &Value,
    name: &String,
    v: &Value,
) -> JuizResult<()> {
    log::trace!("setup_broker_factory(name={name:}) called");
    // 他のプラグインと同じく conf の親ディレクトリからの相対で解決する (#284)。絶対パスはそのまま
    let working_dir = system.get_working_dir();
    let plugin_filename =
        concat_dirname(v, plugin_name_to_file_name(&name.to_string()), working_dir)?;
    let plugin: RustPlugin = RustPlugin::load_with_abi(plugin_filename, RustPluginAbi::from_conf(v)?)?;
    // C ABI の入口があればそちらで読む。そのときは rustc・juiz_sdk の版の検査 (#450) はしない
    // (docs/spec/broker-plugin-abi.md §11)
    if let Some(entry_fn) = plugin.broker_cabi_entry() {
        let keep: Arc<dyn std::any::Any + Send + Sync> = plugin.library();
        // SAFETY: broker_factory_cabi は §3.1 の入口
        let entry = unsafe { BrokerEntry::load(entry_fn, &plugin.path().display().to_string(), Some(keep)) }?;
        log::debug!(
            "BrokerFactory (name={name:}) is loaded through the broker plugin C ABI (type_name={})",
            entry.type_name()
        );
        let (bf, bpf) = cabi_broker_factories(entry, system.core_broker().clone())?;
        system.register_broker_factories_wrapper(BrokerFactoriesWrapper::new(Some(plugin), bf, bpf)?)?;
        return Ok(());
    }
    let bf;
    let bpf;
    unsafe {
        // ブローカーのプラグインは Rust ABI で読み込むので、コンパイラと juiz_sdk の版がそろっているか先に確かめる。
        // broker_factory_build_info が無い (0.2.7 までの) プラグインは警告を出して読み込む (issue #450)
        plugin.check_build_info("broker_factory")?;
        {
            type BrokerFactorySymbolType<'a> = libloading::Symbol<
                'a,
                unsafe extern "Rust" fn(CoreBrokerPtr) -> JuizResult<Arc<Mutex<dyn BrokerFactory>>>,
            >;
            type BrokerProxyFactorySymbolType<'a> = libloading::Symbol<
                'a,
                unsafe extern "Rust" fn() -> JuizResult<Arc<Mutex<dyn BrokerProxyFactory>>>,
            >;
            let symbol_bf = plugin.load_symbol::<BrokerFactorySymbolType>(b"broker_factory")?;
            bf = (symbol_bf)(system.core_broker().clone())
                .with_context(|| format!("calling symbol 'broker_factory'. arg is {manifest:}"))?;
            log::trace!(
                "BrokerFactory (type_name={:?}) created.",
                juiz_lock(&bf)?.type_name()
            );
            let symbol_bpf =
                plugin.load_symbol::<BrokerProxyFactorySymbolType>(b"broker_proxy_factory")?;
            bpf = (symbol_bpf)().with_context(|| {
                format!("calling symbol 'broker_proxy_factory'. arg is {manifest:}")
            })?;
            log::trace!(
                "BrokerProxyFactory (type_name={:?}) created.",
                juiz_lock(&bpf)?.type_name()
            );
        }
        system.register_broker_factories_wrapper(BrokerFactoriesWrapper::new(
            Some(plugin),
            bf,
            bpf,
        )?)?;
    }
    Ok(())
}

pub fn setup_brokers(system: &mut System, manifest: &Value) -> JuizResult<()> {
    log::trace!("system_builder::setup_brokers() called");
    for p in get_array(manifest)?.iter() {
        let type_name = obj_get_str(p, "type_name")?;
        // ipc ブローカーは名前を省略できる (juiz になる)
        let name = obj_get_str(p, "name").unwrap_or("(default)");
        let mut p = p.clone();
        if crate::brokers::port_policy::PORT_POLICY_BROKER_TYPES.contains(&type_name) {
            // port_fallback・adopt_master の知らない値はブローカーを立てる前にエラーにする (issue #392)
            crate::brokers::port_policy::PortPolicy::from_manifest(&p)
                .with_context(|| format!("broker '{name}' ({type_name}) in 'brokers'"))?;
        }
        if type_name == "http" {
            super::http_broker::resolve_static_filepaths(
                &mut p,
                system.get_working_dir().as_deref(),
            );
        } else {
            add_conf_dir(&mut p, system.get_working_dir().as_deref());
        }
        let _ = system.create_broker(&p)?;
        log::info!("Broker({:}:{:}) Created", name, type_name);
    }
    Ok(())
}

/// C ABI のブローカーなどが conf からの相対パス (ros2 の msg_paths など) を解決できるよう、manifest に
/// conf の親ディレクトリの絶対パス `conf_dir` を足す (docs/spec/broker-plugin-abi.md §5.5、#667)。
/// conf を使わずに System を作ったときと、conf に書いてあるときは足さない
fn add_conf_dir(manifest: &mut Value, working_dir: Option<&std::path::Path>) {
    let (Some(dir), Some(obj)) = (working_dir, manifest.as_object_mut()) else {
        return;
    };
    if obj.contains_key("conf_dir") {
        return;
    }
    let abs = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    obj.insert("conf_dir".to_owned(), jvalue!(abs.to_string_lossy()));
}

pub fn setup_broker_proxies(system: &mut System, manifest: &Value) -> JuizResult<()> {
    log::trace!("system_builder::setup_broker_proxies() called");
    for p in get_array(manifest)?.iter() {
        let type_name = obj_get_str(p, "type_name")?;
        let name = obj_get_str(p, "name")?;
        let _ = system.create_broker_proxy(&p)?;
        log::info!("BrokerProxy({:}:{:}) Created", name, type_name);
    }
    Ok(())
}

pub fn cleanup_brokers(system: &mut System) -> JuizResult<()> {
    log::trace!("system_builder::cleanup_brokers() called");
    let r = system
        .core_broker()
        .lock_mut()
        .and_then(|mut cb| cb.worker_mut().store_mut().clear());
    system.cleanup_brokers()?;
    log::trace!("system_builder::cleanup_brokers() exit");
    r
}

#[cfg(test)]
mod conf_dir_tests {
    use super::*;

    #[test]
    fn conf_dir_is_added_as_absolute_path() {
        let mut m = jvalue!({ "type_name": "ros2" });
        add_conf_dir(&mut m, Some(std::path::Path::new("confs")));
        let dir = m["conf_dir"].as_str().unwrap();
        assert!(std::path::Path::new(dir).is_absolute(), "{dir}");
        assert!(dir.ends_with("confs"), "{dir}");
        // conf に書いてあれば、そのまま
        let mut m = jvalue!({ "type_name": "ros2", "conf_dir": "/x" });
        add_conf_dir(&mut m, Some(std::path::Path::new("confs")));
        assert_eq!(m["conf_dir"], jvalue!("/x"));
        // conf を使わないときは足さない
        let mut m = jvalue!({ "type_name": "ros2" });
        add_conf_dir(&mut m, None);
        assert!(m.get("conf_dir").is_none());
    }
}
