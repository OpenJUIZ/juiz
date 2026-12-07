use crate::plugin::RustPlugin;
use crate::prelude::*;
use std::sync::{Arc, Mutex};

use super::{
    execution_context_factory::ExecutionContextFactory,
    execution_context_control::ExecutionContextControl,
    execution_context_runner::ExecutionContextRunner,
};

pub struct ExecutionContextRunnerFactory {
    core: ObjectCore,
    ec_factory: Arc<Mutex<dyn ExecutionContextFactory>>,
    /// 読まないが、ファクトリが生きている間はプラグインのライブラリを読み込んだままにするために持つ
    #[allow(dead_code)]
    plugin: Option<RustPlugin>,
}

impl ExecutionContextRunnerFactory {
    pub fn new(
        plugin: Option<RustPlugin>,
        ec_factory: Arc<Mutex<dyn ExecutionContextFactory>>,
    ) -> JuizResult<Arc<Mutex<ExecutionContextRunnerFactory>>> {
        let type_name = juiz_lock(&ec_factory)?.type_name().to_string();
        Ok(Arc::new(Mutex::new(ExecutionContextRunnerFactory {
            plugin,
            core: ObjectCore::create_factory(
                JuizObjectClass::ExecutionContextFactory("ExecutionContextHolderFactory"),
                type_name.as_str(),
            ),
            ec_factory,
        })))
    }

    pub fn create(&self, manifest: Value) -> JuizResult<Arc<Mutex<dyn ExecutionContextControl>>> {
        let f = juiz_lock(&self.ec_factory)?;
        let auto_start = match obj_get_bool(&manifest, "auto_start") {
            Ok(v) => v,
            Err(_) => false,
        };
        let namespace = juiz_sdk::identifier::namespace_from_manifest(&manifest)?;
        Ok(ExecutionContextRunner::new(
            f.type_name(),
            f.create(manifest)?,
            auto_start,
            namespace.as_str(),
        )?)
    }
}

impl JuizObjectCoreHolder for ExecutionContextRunnerFactory {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for ExecutionContextRunnerFactory {}
