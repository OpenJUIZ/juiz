mod container_process;
// ContainerPtr は 0.11 まで juiz_sdk::containers にあった (ホストだけが使うので移した、issue #753)
mod container_ptr;
pub use container_ptr::ContainerPtr;
mod stack;
pub use stack::{container_stack_factory, ContainerStackFactoryStruct};

mod container_factory;
mod container_process_factory;
mod implementations;

use crate::prelude::*;

pub use container_factory::{ContainerFactory, ContainerFactoryPtr};
pub use container_process_factory::{ContainerProcessFactory, ContainerProcessFactoryPtr};

pub use implementations::BindedContainerFunctionType;
use implementations::ContainerProcessFactoryImpl;
pub(crate) use implementations::{PluginContainerFactory, PluginContainerProcessFactory};

pub use implementations::{ContainerImpl, ContainerProxy};
pub use implementations::composite_container_process_factory_create;
pub(crate) use implementations::{composite_container_new, CompositeContainer};

pub fn container_process_factory_create_from_trait(
    manifest: ProcessManifest,
    constructor: BindedContainerFunctionType,
) -> JuizResult<ContainerProcessFactoryPtr> {
    Ok(ContainerProcessFactoryPtr::new(
        ContainerProcessFactoryImpl::new_t(manifest, constructor)?,
    ))
}

pub use implementations::{bind_container_function, bind_container_function_readonly};
pub use implementations::container_factory_create;
pub use implementations::container_process_factory_create;
pub use implementations::{container_factory_from_struct, container_process_factory_from_struct};
