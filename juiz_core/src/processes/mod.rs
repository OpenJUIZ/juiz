mod implementations;
mod process_factory;

pub(crate) use implementations::{
    ProcessFactoryImpl,
    PluginProcessFactory,
};
// Process のトレイトと ProcessPtr は 0.11 まで juiz_sdk::processes にあった (ホストだけが使うので移した、issue #753)
mod process;
mod process_ptr;
pub use process::{Process, ProcessBodyFunctionTrait, ProcessBodyFunctionType};
pub use process_ptr::ProcessPtr;
pub use process_factory::{ProcessFactory, ProcessFactoryPtr};

pub(crate) use implementations::{composite_invalid, CompositeBody, CompositeSlotMap};
pub use implementations::{
    CompositeChildFactory,
    CompositeProcessFactory,
    ProcessProxy,
};

use crate::prelude::*;
use juiz_sdk::manifests::CompositeManifest;

pub use implementations::process_new;
pub(crate) use implementations::ProcessImpl;

pub fn process_factory_create(
    manifest: ProcessManifest,
    function: ProcessBodyFunctionType,
) -> JuizResult<ProcessFactoryPtr> {
    Ok(ProcessFactoryPtr::new(ProcessFactoryImpl::new(
        manifest, function,
    )?))
}

pub fn process_factory_create_from_trait(
    manifest: ProcessManifest,
    function: impl Fn(CapsuleMap) -> JuizResult<Capsule> + 'static,
) -> JuizResult<ProcessFactoryPtr> {
    log::trace!("【呼出】process_factory_create_from_trait()");
    Ok(ProcessFactoryPtr::new(
        ProcessFactoryImpl::new_from_closure(manifest, function)?,
    ))
}

/// Container を含まない Composite の Factory を作る (issue #167)
///
/// `lookup` は子の type_name から、同じ juiz プロセスに登録された ProcessFactory を返す。
/// システムに登録するときは [`CoreWorker::register_composite`] を使う。
pub fn composite_process_factory_create<F>(
    composite: &CompositeManifest,
    lookup: F,
) -> JuizResult<ProcessFactoryPtr>
where
    F: Fn(&str) -> Option<ProcessFactoryPtr>,
{
    Ok(ProcessFactoryPtr::new(CompositeProcessFactory::new(
        composite, lookup,
    )?))
}
