//! 0.10 までの CoreWorker のメソッド名 (リファクタリング Step 8、issue #751)。0.11 の間だけ残す。
#![allow(missing_docs)]

use std::sync::{Arc, Mutex};

use juiz_sdk::{
    identifier::{ContainerIdentifier, ProcessIdentifier},
    manifests::{ContainerProfile, ProcessProfile},
};

use super::CoreWorker;
use crate::{ecs::execution_context_control::ExecutionContextControl, prelude::*};

impl CoreWorker {
    /// 古い名前。[`Self::process`] を使う
    #[deprecated(since = "0.11.0", note = "use process")]
    pub fn process_from_identifier(
        &self,
        identifier: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        self.process(identifier, create_when_not_found)
    }

    /// 古い名前。[`Self::process_by_type_and_name`] を使う
    #[deprecated(since = "0.11.0", note = "use process_by_type_and_name")]
    pub fn process_from_typename_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        self.process_by_type_and_name(type_name, name)
    }

    /// 古い名前。[`Self::create_process`] を使う
    #[deprecated(since = "0.11.0", note = "use create_process")]
    pub fn create_process_ref(&mut self, manifest: &ProcessManifest) -> JuizResult<ProcessPtr> {
        self.create_process(manifest)
    }

    /// 古い名前。[`Self::destroy_process`] を使う
    #[deprecated(since = "0.11.0", note = "use destroy_process")]
    pub fn destroy_process_ref(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessPtr> {
        self.destroy_process(identifier)
    }

    /// 古い名前。[`Self::create_container_process`] を使う
    #[deprecated(since = "0.11.0", note = "use create_container_process")]
    pub fn create_container_process_ref(
        &mut self,
        container: ContainerPtr,
        manifest: &ProcessManifest,
    ) -> JuizResult<ProcessPtr> {
        self.create_container_process(container, manifest)
    }

    /// 古い名前。[`Self::destroy_container_process`] を使う
    #[deprecated(since = "0.11.0", note = "use destroy_container_process")]
    pub fn destroy_container_process_ref(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessProfile> {
        self.destroy_container_process(identifier)
    }

    /// 古い名前。[`Self::container_process`] を使う
    #[deprecated(since = "0.11.0", note = "use container_process")]
    pub fn container_process_from_id(&self, id: &ProcessIdentifier) -> JuizResult<ProcessPtr> {
        self.container_process(id)
    }

    /// 古い名前。[`Self::container_process_by_type_and_name`] を使う
    #[deprecated(since = "0.11.0", note = "use container_process_by_type_and_name")]
    pub fn container_process_from_typename_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        self.container_process_by_type_and_name(type_name, name)
    }

    /// 古い名前。[`Self::any_process`] を使う
    #[deprecated(since = "0.11.0", note = "use any_process")]
    pub fn any_process_from_identifier(
        &self,
        id: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        self.any_process(id, create_when_not_found)
    }

    /// 古い名前。[`Self::any_process_by_type_and_name`] を使う
    #[deprecated(since = "0.11.0", note = "use any_process_by_type_and_name")]
    pub fn any_process_from_typename_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ProcessPtr> {
        self.any_process_by_type_and_name(type_name, name)
    }

    /// 古い名前。[`Self::create_container`] を使う
    #[deprecated(since = "0.11.0", note = "use create_container")]
    pub fn create_container_ref(
        &mut self,
        type_name: &str,
        name: &str,
        args: CapsuleMap,
    ) -> JuizResult<ContainerPtr> {
        self.create_container(type_name, name, args)
    }

    /// 古い名前。[`Self::destroy_container`] を使う
    #[deprecated(since = "0.11.0", note = "use destroy_container")]
    pub fn destroy_container_ref(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerProfile> {
        self.destroy_container(identifier)
    }

    /// 古い名前。[`Self::container`] を使う
    #[deprecated(since = "0.11.0", note = "use container")]
    pub fn container_from_identifier(
        &mut self,
        id: &ContainerIdentifier,
    ) -> JuizResult<ContainerPtr> {
        self.container(id)
    }

    /// 古い名前。[`Self::container_by_type_and_name`] を使う
    #[deprecated(since = "0.11.0", note = "use container_by_type_and_name")]
    pub fn container_from_typename_and_name(
        &self,
        type_name: &str,
        name: &str,
    ) -> JuizResult<ContainerPtr> {
        self.container_by_type_and_name(type_name, name)
    }

    /// 古い名前。[`Self::create_ec`] を使う
    #[deprecated(since = "0.11.0", note = "use create_ec")]
    pub fn create_ec_ref(
        &mut self,
        manifest: Value,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextControl>>> {
        self.create_ec(&manifest.try_into()?)
    }

    /// 古い名前。[`Self::ec`] を使う
    #[deprecated(since = "0.11.0", note = "use ec")]
    pub fn ec_from_id(
        &self,
        id: &Identifier,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextControl>>> {
        self.ec(id)
    }

    /// 古い名前。[`Self::process_proxy`] を使う
    #[deprecated(since = "0.11.0", note = "use process_proxy")]
    pub fn process_proxy_from_identifier(
        &self,
        identifier: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        self.process_proxy(identifier, create_when_not_found)
    }

    /// 古い名前。[`Self::container_proxy`] を使う
    #[deprecated(since = "0.11.0", note = "use container_proxy")]
    pub fn container_proxy_from_identifier(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerPtr> {
        self.container_proxy(identifier)
    }

    /// 古い名前。[`Self::container_process_proxy`] を使う
    #[deprecated(since = "0.11.0", note = "use container_process_proxy")]
    pub fn container_process_proxy_from_identifier(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessPtr> {
        self.container_process_proxy(identifier)
    }

    /// 古い名前。[`Self::any_process_proxy`] を使う
    #[deprecated(since = "0.11.0", note = "use any_process_proxy")]
    pub fn any_process_proxy_from_identifier(
        &mut self,
        identifier: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        self.any_process_proxy(identifier, create_when_not_found)
    }

    /// 古い名前。[`Self::ec_proxy`] を使う
    #[deprecated(since = "0.11.0", note = "use ec_proxy")]
    pub fn ec_proxy_from_identifier(
        &mut self,
        identifier: &Identifier,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextControl>>> {
        self.ec_proxy(identifier)
    }

    /// 古い名前。[`Self::option_mut`] を使う
    #[deprecated(since = "0.11.0", note = "use option_mut")]
    pub fn get_opt_mut(&mut self) -> &mut Value {
        self.option_mut()
    }
}
