use crate::connections::ConnectionFactoryImpl;
use crate::containers::ContainerImpl;
use crate::prelude::*;
use crate::processes::ProcessImpl;
use juiz_sdk::anyhow::anyhow;
use juiz_sdk::manifests::ProcessProfile;
use std::sync::Arc;

pub type BindedContainerFunctionType = Arc<dyn Fn(ContainerPtr, CapsuleMap) -> JuizResult<Capsule>>;

pub struct ContainerProcessFactoryImpl {
    core: ObjectCore,
    manifest: ProcessManifest,
    binded_function: BindedContainerFunctionType,
}

impl std::fmt::Debug for ContainerProcessFactoryImpl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContainerProcessFactoryImpl")
            .field("core", &self.core)
            .field("manifest", &self.manifest)
            .field("binded_function", &"{}".to_owned())
            .finish()
    }
}

impl ContainerProcessFactoryImpl {
    pub fn new_t(
        manifest: ProcessManifest,
        function: BindedContainerFunctionType,
    ) -> JuizResult<Self> {
        Ok(ContainerProcessFactoryImpl {
            core: ObjectCore::create_factory(
                JuizObjectClass::ContainerProcessFactory("ContainerProcessFactoryImpl"),
                manifest.type_name.clone(),
            ),
            manifest,
            binded_function: function,
        })
    }
}

impl JuizObjectCoreHolder for ContainerProcessFactoryImpl {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for ContainerProcessFactoryImpl {
    fn profile_full(&self) -> JuizResult<Value> {
        let mut v = self.core.profile_full()?;
        let vv = self
            .manifest
            .arguments
            .iter()
            .map(|v| serde_json::to_value(v))
            .collect::<serde_json::Result<Vec<Value>>>()?;
        obj_merge_mut(
            &mut v,
            &jvalue!({
                "arguments": vv,
                "language": self.manifest.language,
            }),
        )?;
        Ok(v)
    }
}

pub fn bind_container_function<T: 'static>(
    function: impl Fn(&mut ContainerImpl<T>, CapsuleMap) -> JuizResult<Capsule> + 'static,
) -> BindedContainerFunctionType {
    Arc::new(move |container, args| -> JuizResult<Capsule> {
        match container.lock_mut()?.downcast_mut::<ContainerImpl<T>>() {
            Some(c) => (function)(c, args),
            None => Err(anyhow!(JuizError::ContainerDowncastingError {
                identifier: format!(
                    "{} (the container is not the type this container process expects. \
                     If one of them is loaded through the Rust plugin C ABI and the other through the Rust ABI, \
                     rebuild the container and its container processes with the same juiz_sdk)",
                    container.identifier()
                )
            })),
        }
    })
}

/// readonly の ContainerProcess 用 (docs/spec/transformations.md §14、issue #377)。
///
/// Container を読み出しロックで取り、`&ContainerImpl<T>` で関数に渡す。同じ Container の readonly 同士は
/// 並行に走る。呼び出しの間、そのスレッドからの ContainerPose への書き込みは `PoseNotWritableError` になる。
/// ホストの中の他言語の Container (Python・C++ など) にも使うので `T: Sync` は求めない。
/// 他言語の利用者の状態を書き換えないことは、それぞれの言語の書き方で守る
pub fn bind_container_function_readonly<T: 'static>(
    function: impl Fn(&ContainerImpl<T>, CapsuleMap) -> JuizResult<Capsule> + 'static,
) -> BindedContainerFunctionType {
    Arc::new(move |container, args| -> JuizResult<Capsule> {
        let guard = container.lock()?;
        match guard.downcast_ref::<ContainerImpl<T>>() {
            Some(c) => {
                let _readonly = juiz_sdk::transformations::ReadonlyScope::enter(&c.pose_handle());
                (function)(c, args)
            }
            None => Err(anyhow!(JuizError::ContainerDowncastingError {
                identifier: format!(
                    "{} (the container is not the type this container process expects)",
                    container.identifier()
                )
            })),
        }
    })
}

impl ContainerProcessFactory for ContainerProcessFactoryImpl {
    fn create_container_process(
        &self,
        container: ContainerPtr,
        manifest: &ProcessManifest,
    ) -> JuizResult<ProcessPtr> {
        log::trace!("【呼出】ContainerProcessFactoryImpl::create_container_process(container, manifest={:?})", manifest);

        let function_clone = self.binded_function.clone();
        let func = move |args| -> JuizResult<Capsule> { function_clone(container.clone(), args) };
        Ok(ProcessPtr::new(
            ProcessImpl::new_from_clousure_and_class_name(
                JuizObjectClass::ContainerProcess("ContainerProcessImpl"),
                self.manifest.build_instance_manifest(manifest.clone())?,
                func,
                Box::new(ConnectionFactoryImpl::new()),
            )?,
        ))
    }

    fn destroy_container_process(&mut self, proc: ProcessPtr) -> JuizResult<ProcessProfile> {
        log::trace!(
            "ContainerProcessFactoryImpl({})::destroy_container_process() called",
            self.type_name()
        );
        // ContainerProcess は ProcessImpl として作っているので、ここではダウンキャストしない。
        // Container への参照はプロセスのクロージャが持っていて、プロセスが破棄されると解放される。
        let prof = proc.lock()?.profile()?;
        log::trace!(
            "ContainerFactoryImpl({})::destroy_container_process() exit",
            self.type_name()
        );
        Ok(prof)
    }

    fn manifest(&self) -> JuizResult<ProcessManifest> {
        Ok(self.manifest.clone())
    }

    fn body(&self) -> JuizResult<BindedContainerFunctionType> {
        Ok(self.binded_function.clone())
    }
}
