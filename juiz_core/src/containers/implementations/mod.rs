mod composite_container;
mod container_factory_impl;
mod plugin_container_factory;
mod container_process_factory_impl;
mod plugin_container_process_factory;
mod container_process_ptr;
mod container_proxy;

use std::sync::Arc;

use crate::containers::ContainerPtr;

use container_factory_impl::{ContainerConstructor, ContainerFactoryImpl};
pub use plugin_container_factory::PluginContainerFactory;
pub use container_process_factory_impl::ContainerProcessFactoryImpl;
pub use plugin_container_process_factory::PluginContainerProcessFactory;
pub use container_proxy::ContainerProxy;
pub use juiz_sdk::containers::ContainerImpl;

pub use container_process_factory_impl::{bind_container_function, bind_container_function_readonly};
use juiz_sdk::prelude::*;

use super::{ContainerFactoryPtr, ContainerProcessFactoryPtr};
pub use container_process_factory_impl::BindedContainerFunctionType;

pub use composite_container::{
    composite_container_new, CompositeContainer, CompositeContainerProcessFactory,
};

pub fn container_factory_create(
    manifest: ContainerManifest,
    constructor: Arc<ContainerConstructor>,
) -> JuizResult<ContainerFactoryPtr> {
    Ok(ContainerFactoryPtr::new(ContainerFactoryImpl::new(
        manifest,
        constructor,
    )?))
}

/// Rust ABI のファクトリ ([`juiz_sdk::factory::container_factory`] が作るもの) から Factory を作る。
/// 中身 ([`juiz_sdk::containers::SharedContainer`]) を [`ContainerPtr`] に包む (issue #753)
pub fn container_factory_from_struct(
    factory: juiz_sdk::factory::ContainerFactoryStruct,
) -> JuizResult<ContainerFactoryPtr> {
    let juiz_sdk::factory::ContainerFactoryStruct(manifest, constructor) = factory;
    container_factory_create(
        manifest,
        Arc::new(move |m: ContainerManifest, args: CapsuleMap| {
            ContainerPtr::from_shared(constructor(m, args)?)
        }),
    )
}

/// Rust ABI のファクトリ ([`juiz_sdk::factory::container_process_factory`] が作るもの) から Factory を作る。
/// 関数には [`ContainerPtr`] の中身を渡す (issue #753)
pub fn container_process_factory_from_struct(
    factory: juiz_sdk::factory::ContainerProcessFactoryStruct,
) -> JuizResult<ContainerProcessFactoryPtr> {
    let juiz_sdk::factory::ContainerProcessFactoryStruct(manifest, function) = factory;
    container_process_factory_create(
        manifest,
        Arc::new(move |c: ContainerPtr, args: CapsuleMap| function(c.shared(), args)),
    )
}

pub fn container_process_factory_create(
    manifest: ProcessManifest,
    constructor: Arc<dyn Fn(ContainerPtr, CapsuleMap) -> JuizResult<Capsule> + 'static>,
) -> JuizResult<ContainerProcessFactoryPtr> {
    Ok(ContainerProcessFactoryPtr::new(
        ContainerProcessFactoryImpl::new_t(manifest, constructor)?,
    ))
}

/// スロットを持つ Composite の Factory を作る (issue #168)
///
/// `lookup` は子の type_name から、同じ juiz プロセスに登録された ProcessFactory か ContainerProcessFactory を返す。
/// システムに登録するときは [`CoreWorker::register_composite_container`] を使う。
pub fn composite_container_process_factory_create<F>(
    composite: &juiz_sdk::manifests::CompositeManifest,
    lookup: F,
) -> JuizResult<ContainerProcessFactoryPtr>
where
    F: Fn(&str) -> Option<crate::processes::CompositeChildFactory>,
{
    Ok(ContainerProcessFactoryPtr::new(
        CompositeContainerProcessFactory::new(composite, lookup)?,
    ))
}
