use crate::plugin::JuizObjectPlugin;
use crate::prelude::*;
use crate::processes::ProcessBodyFunctionTrait;
use std::cell::RefCell;
use std::sync::Arc;

pub struct PluginProcessFactory {
    core: ObjectCore,
    process_factory: ProcessFactoryPtr,
    processes: RefCell<Vec<ProcessPtr>>,
    plugin: JuizObjectPlugin,
}

impl PluginProcessFactory {
    pub fn new(plugin: JuizObjectPlugin, process_factory: ProcessFactoryPtr) -> JuizResult<Self> {
        Ok(PluginProcessFactory {
            core: ObjectCore::create_factory(
                // profile の __class__ に出る名前。ワイヤ形式を変えないため 0.10 までの型名のまま (#751)
                JuizObjectClass::ProcessFactory("ProcessFactoryWrapper"),
                process_factory.type_name(),
            ),
            plugin,
            process_factory,
            processes: RefCell::new(vec![]),
        })
    }
}

impl JuizObjectCoreHolder for PluginProcessFactory {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for PluginProcessFactory {
    fn profile_full(&self) -> JuizResult<Value> {
        log::trace!(
            "ProcessFactoryWrapper({:})::profile_full() called",
            self.type_name()
        );
        let prof = self.plugin.profile_full().unwrap();
        let v = self.core.profile_full()?;
        let proc_prof = self.process_factory.lock()?.profile_full()?;
        let lang = obj_get_str(&proc_prof, "language")?.to_owned();

        Ok(obj_merge(
            v,
            &jvalue!({
                "plugin": prof,
                "language": lang,
                "given_process_factory": proc_prof,
            }),
        )?
        .into())
    }
}

impl ProcessFactory for PluginProcessFactory {
    fn create_process(&self, manifest: &ProcessManifest) -> JuizResult<ProcessPtr> {
        log::trace!(
            "ProcessFactoryWrapper::create_process(manifest={:?}) called",
            manifest
        );
        let p = self.process_factory.lock()?.create_process(manifest)?;
        self.processes.borrow_mut().push(p.clone());
        Ok(p)
    }

    fn manifest(&self) -> JuizResult<ProcessManifest> {
        self.process_factory.lock()?.manifest()
    }

    fn body(&self) -> JuizResult<Arc<ProcessBodyFunctionTrait>> {
        self.process_factory.lock()?.body()
    }
}

impl Drop for PluginProcessFactory {
    fn drop(&mut self) {
        log::trace!("ProcecssFactoryWrapper()::drop() called");
    }
}
