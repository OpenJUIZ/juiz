//! Container の上に重ねる Container の Factory (0.11 までは juiz_sdk::factory にあった、issue #753)。
//!
//! 関数が親の [`ContainerPtr`] を受け取るので、ホストの型に依存する。juiz_core にリンクする定義だけが使える。

use std::sync::Arc;

use crate::prelude::*;

pub struct ContainerStackFactoryStruct(
    pub ContainerManifest,
    pub Arc<dyn Fn(ContainerManifest, ContainerPtr) -> JuizResult<ContainerPtr> + 'static>,
);

pub fn container_stack_factory<T: 'static>(
    manifest: ContainerManifest,
    function: impl Fn(ContainerManifest, ContainerPtr) -> JuizResult<Box<T>> + 'static,
) -> ContainerStackFactoryStruct {
    ContainerStackFactoryStruct(
        manifest,
        Arc::new(bind_container_stack_constructor(function)),
    )
}

pub fn bind_container_stack_constructor<T: 'static>(
    function: impl Fn(ContainerManifest, ContainerPtr) -> JuizResult<Box<T>>,
) -> impl Fn(ContainerManifest, ContainerPtr) -> JuizResult<ContainerPtr> {
    move |cn: ContainerManifest, cp: ContainerPtr| -> JuizResult<ContainerPtr> {
        Ok(ContainerPtr::new(ContainerImpl::new(
            cn.clone(),
            function(cn, cp)?,
        )?))
    }
}

