//! 0.10 までの System のメソッド名 (リファクタリング Step 8、issue #751)。0.11 の間だけ残す。
//!
//! builder の形 (`self` を受けて `Self` を返す) のものは `with_…`、値を返すだけのものは `get_` なしにそろえた。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use juiz_sdk::broker_cabi::JuizBrokerEntryFn;

use super::system::{SubsystemCheckFunctionType, System};
use crate::brokers::broker_factories::BrokerFactories;
use crate::brokers::builtin_broker_factories::{BrokerFactoryFunction, BrokerProxyFactoryFunction};
use crate::prelude::*;

impl System {
    /// 古い名前。[`Self::with_builtin_broker_factory`] を使う
    #[deprecated(since = "0.11.0", note = "use with_builtin_broker_factory")]
    pub fn add_builtin_broker_factory(
        self,
        broker_factory: BrokerFactoryFunction,
        broker_proxy_factory: BrokerProxyFactoryFunction,
    ) -> Self {
        self.with_builtin_broker_factory(broker_factory, broker_proxy_factory)
    }

    /// 古い名前。[`Self::with_builtin_cabi_broker`] を使う
    #[deprecated(since = "0.11.0", note = "use with_builtin_cabi_broker")]
    pub fn add_builtin_cabi_broker(self, entry: JuizBrokerEntryFn) -> Self {
        self.with_builtin_cabi_broker(entry)
    }

    /// 古い名前。[`Self::with_working_dir`] を使う
    #[deprecated(since = "0.11.0", note = "use with_working_dir")]
    pub fn set_working_dir(self, path: &Path) -> Self {
        self.with_working_dir(path)
    }

    /// 古い名前。[`Self::with_subsystem_check`] を使う
    #[deprecated(since = "0.11.0", note = "use with_subsystem_check")]
    pub fn set_subsystem_check(self, check: Box<SubsystemCheckFunctionType>) -> Self {
        self.with_subsystem_check(check)
    }

    /// 古い名前。[`Self::with_naming_probe`] を使う
    #[deprecated(since = "0.11.0", note = "use with_naming_probe")]
    pub fn set_naming_probe(
        self,
        probe: Box<dyn crate::naming::ProfileProbe>,
        kinds: Vec<String>,
    ) -> Self {
        self.with_naming_probe(probe, kinds)
    }

    /// 古い名前。[`Self::working_dir`] を使う
    #[deprecated(since = "0.11.0", note = "use working_dir")]
    pub fn get_working_dir(&self) -> Option<PathBuf> {
        self.working_dir()
    }

    /// 古い名前。[`Self::with_broker_proxy`] を使う
    #[deprecated(since = "0.11.0", note = "use with_broker_proxy")]
    pub fn add_systemproxy_by_id(self, id_opt: Option<Identifier>) -> JuizResult<Self> {
        self.with_broker_proxy(id_opt)
    }

    /// 古い名前。[`Self::with_subsystem`] を使う
    #[deprecated(since = "0.11.0", note = "use with_subsystem")]
    pub fn add_subsystem_by_id(self, id_opt: Option<Identifier>) -> JuizResult<Self> {
        self.with_subsystem(id_opt)
    }

    /// 古い名前。[`Self::with_http_broker`] を使う
    #[deprecated(since = "0.11.0", note = "use with_http_broker")]
    pub fn start_http_broker(self, flag_start: bool) -> Self {
        self.with_http_broker(flag_start)
    }

    /// 古い名前。[`Self::register_broker_factories`] を使う
    #[deprecated(since = "0.11.0", note = "use register_broker_factories")]
    pub fn register_broker_factories_wrapper(
        &mut self,
        bf: Arc<Mutex<BrokerFactories>>,
    ) -> JuizResult<Arc<Mutex<BrokerFactories>>> {
        self.register_broker_factories(bf)
    }
}
