//! conf の JSON を書かずに System を組む builder と、起動した System から実際のポートを取り出す口 (#750)。

use std::sync::{Arc, RwLock};

use crate::brokers::builtin_broker_factories::{
    BrokerFactoryFunction, BrokerProxyFactoryFunction, JuizBrokerEntryFn,
};
use crate::prelude::*;
use juiz_sdk::anyhow::anyhow;
use crate::processes::ProcessBodyFunctionType;

/// テスト用の System の組み立て。
///
/// ```no_run
/// use juiz_core::prelude::*;
/// use juiz_core::testing::{SystemTestExt, TestSystem};
///
/// fn inc(args: CapsuleMap) -> JuizResult<Capsule> {
///     let a = args.get_int("arg1")?;
///     Ok(jvalue!(a + 1).into())
/// }
///
/// # fn main() -> JuizResult<()> {
/// TestSystem::new("my_test")
///     .http()
///     .process_fn(ProcessManifest::new("inc").add_int_arg("arg1", "", 0), inc)
///     .process("inc", "inc0")
///     .build()?
///     .run_and_do_once(|system| {
///         let port = system.http_port()?;
///         println!("listening on {port}");
///         Ok(())
///     })
/// # }
/// ```
///
/// - HTTP ブローカーは既定で立てない。[`Self::http`] でポート 0 (OS が空いている番号を選ぶ) で立てる。
///   使用中のポートを取り直したり、使用中の相手を親にしたりはしない (`port_fallback: error`、`adopt_master: false`)
/// - Process の Factory は Rust の関数で登録する ([`Self::process_fn`])。プラグインを読む設定や、
///   ここに無い conf の項目は [`Self::conf`]・[`Self::option`] でそのまま書ける
/// - 組み込みのブローカーはこの System だけに登録する ([`System::with_builtin_broker_factory`])
pub struct TestSystem {
    manifest: Value,
    factories: Vec<(ProcessManifest, ProcessBodyFunctionType)>,
    processes: Vec<ProcessManifest>,
    builtin_broker_factories: Vec<(BrokerFactoryFunction, BrokerProxyFactoryFunction)>,
    builtin_cabi_brokers: Vec<JuizBrokerEntryFn>,
}

impl TestSystem {
    /// 名前だけの System。HTTP ブローカーは立てない
    pub fn new(name: &str) -> Self {
        TestSystem {
            manifest: jvalue!({
                "name": name,
                "option": { "http_broker": { "start": false } }
            }),
            factories: Vec::new(),
            processes: Vec::new(),
            builtin_broker_factories: Vec::new(),
            builtin_cabi_brokers: Vec::new(),
        }
    }

    /// HTTP ブローカーをポート 0 で立てる。実際のポートは起動後に [`SystemTestExt::http_port`] で取り出す
    pub fn http(self) -> Self {
        self.option(
            "http_broker",
            jvalue!({
                "start": true,
                "port": 0,
                "port_fallback": "error",
                "adopt_master": false
            }),
        )
    }

    /// conf の一番上の項目 `key` を `value` にする (`plugins`・`processes`・`brokers` など)
    pub fn conf(mut self, key: &str, value: Value) -> Self {
        self.manifest[key] = value;
        self
    }

    /// conf の `option.<key>` を `value` にする
    pub fn option(mut self, key: &str, value: Value) -> Self {
        self.manifest["option"][key] = value;
        self
    }

    /// Rust の関数で Process の Factory を登録する。名前は manifest の type_name
    pub fn process_fn(
        mut self,
        manifest: ProcessManifest,
        function: ProcessBodyFunctionType,
    ) -> Self {
        self.factories.push((manifest, function));
        self
    }

    /// [`Self::process_fn`] で登録した Factory から Process を作る。setup() の後に作るので、
    /// conf の `processes` と違ってプラグインの Factory は使えない (そちらは [`Self::conf`] で書く)
    pub fn process(self, type_name: &str, name: &str) -> Self {
        self.process_manifest(ProcessManifest::new(type_name).name(name))
    }

    /// [`Self::process`] の manifest を自分で書く版 (use_memo などを変えるとき)
    pub fn process_manifest(mut self, manifest: ProcessManifest) -> Self {
        self.processes.push(manifest);
        self
    }

    /// この System だけにブローカーの種類を組み込む ([`System::with_builtin_broker_factory`])
    pub fn builtin_broker_factory(
        mut self,
        broker_factory: BrokerFactoryFunction,
        broker_proxy_factory: BrokerProxyFactoryFunction,
    ) -> Self {
        self.builtin_broker_factories
            .push((broker_factory, broker_proxy_factory));
        self
    }

    /// この System だけに C ABI のブローカーを組み込む ([`System::with_builtin_cabi_broker`])
    pub fn builtin_cabi_broker(mut self, entry: JuizBrokerEntryFn) -> Self {
        self.builtin_cabi_brokers.push(entry);
        self
    }

    /// 組み立てた conf (確かめる・ログに出す用)
    pub fn manifest(&self) -> &Value {
        &self.manifest
    }

    /// System を作って setup() し、Rust の関数の Factory と Process を登録する。ブローカーは起動済み
    pub fn build(self) -> JuizResult<System> {
        let mut system = System::from_config(&SystemConfig::try_from(&self.manifest)?)?;
        for (bf, bpf) in self.builtin_broker_factories {
            system = system.with_builtin_broker_factory(bf, bpf);
        }
        for entry in self.builtin_cabi_brokers {
            system = system.with_builtin_cabi_broker(entry);
        }
        let system = system.setup()?;
        {
            let mut cb = system.core_broker().lock_mut()?;
            let worker = cb.worker_mut();
            for (manifest, function) in self.factories {
                let type_name = manifest.type_name.clone();
                let factory = process_factory_create(manifest, function)?;
                worker
                    .store_mut()
                    .processes
                    .register_factory(&type_name, factory)?;
            }
            for manifest in self.processes {
                worker.create_process(&manifest)?;
            }
        }
        Ok(system)
    }
}

/// 起動した System から、実際に使っているポートや住所を取り出す
pub trait SystemTestExt {
    /// HTTP ブローカーが実際に待ち受けているポート (ポート 0 で起動したときは OS が選んだ番号)
    fn http_port(&self) -> JuizResult<u16>;

    /// `127.0.0.1:<ポート>`。HTTP ブローカーの名前 (ID の住所) と同じ
    fn http_address(&self) -> JuizResult<String> {
        Ok(format!("127.0.0.1:{}", self.http_port()?))
    }

    /// 自分の HTTP ブローカーに `localhost:<ポート>` で繋ぐ BrokerProxy (無ければ作る)
    fn http_proxy(&self) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>>;

    /// この System を親にする conf の `mastersystem` の値。子の conf に入れて起動すると、子はこの System のサブシステムになる。
    /// 同じポートを指定して使用中の相手を親にする (`adopt_master`) 代わりに使う
    fn mastersystem_conf(&self) -> JuizResult<Value> {
        Ok(jvalue!({
            "broker_type": "http",
            "broker_name": format!("localhost:{}", self.http_port()?)
        }))
    }
}

impl SystemTestExt for System {
    fn http_port(&self) -> JuizResult<u16> {
        let name = self
            .broker_name("http")?
            .ok_or_else(|| anyhow!("the HTTP broker is not started"))?;
        port_of(&name).ok_or_else(|| anyhow!("the HTTP broker name '{name}' has no port"))
    }

    fn http_proxy(&self) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        let address = format!("localhost:{}", self.http_port()?);
        self.core_broker()
            .lock()?
            .worker()
            .broker_proxy("http", &address, true)
    }
}

/// `<host>:<port>` の port。0 は起動前の名前なので None
fn port_of(name: &str) -> Option<u16> {
    let (_, port) = name.rsplit_once(':')?;
    port.parse::<u16>().ok().filter(|p| *p != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_of_name() {
        assert_eq!(port_of("127.0.0.1:8080"), Some(8080));
        assert_eq!(port_of("0.0.0.0:0"), None);
        assert_eq!(port_of("local"), None);
    }

    #[test]
    fn builder_writes_conf() {
        let t = TestSystem::new("t")
            .http()
            .conf("processes", jvalue!([]))
            .option("pythonpath", jvalue!(["a"]));
        let m = t.manifest();
        assert_eq!(m["name"], "t");
        assert_eq!(m["option"]["http_broker"]["port"], 0);
        assert_eq!(m["option"]["http_broker"]["port_fallback"], "error");
        assert_eq!(m["option"]["pythonpath"], jvalue!(["a"]));
        assert_eq!(m["processes"], jvalue!([]));
    }
}
