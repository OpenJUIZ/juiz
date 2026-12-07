//! Composite と型の API (issue #749 で core_broker.rs から分けた)

use super::*;

impl CompositeBrokerProxy for CoreBroker {
    fn composite_create(&mut self, manifest: &CompositeManifest) -> JuizResult<ProcessManifest> {
        log::trace!("【呼出】composite_create(type_name={})", manifest.type_name);
        self.worker_mut()
            .register_composite_any(manifest)
            .or_else(|e| {
                log::error!(
                    "【エラー】composite_create(type_name={})。エラーは ({e})",
                    manifest.type_name
                );
                Err(e)
            })
    }

    fn composite_list(&self) -> JuizResult<Vec<String>> {
        self.worker().composite_type_names()
    }

    fn composite_profile(&self, type_name: &str) -> JuizResult<ProcessManifest> {
        self.worker().composite_manifest(type_name)
    }

    fn composite_destroy(&mut self, type_name: &str) -> JuizResult<ProcessManifest> {
        log::trace!("【呼出】composite_destroy(type_name={type_name})");
        self.worker_mut()
            .deregister_composite(type_name)
            .or_else(|e| {
                log::error!("【エラー】composite_destroy(type_name={type_name})。エラーは ({e})");
                Err(e)
            })
    }

    fn composite_container_create(&mut self, manifest: &Value) -> JuizResult<ContainerProfile> {
        log::trace!("【呼出】composite_container_create({manifest})");
        let container =
            crate::core::create_composite_container_from_value(self.worker_mut(), manifest)
                .or_else(|e| {
                    log::error!("【エラー】composite_container_create({manifest})。エラーは ({e})");
                    Err(e)
                })?;
        self.worker().store().container_profile(&container)
    }
}

impl TypeBrokerProxy for CoreBroker {
    fn type_list(&self) -> JuizResult<Vec<crate::types::TypeEntry>> {
        Ok(self.worker().type_registry()?.list())
    }

    fn type_schema(&self, identifier: &str) -> JuizResult<juiz_sdk::types::TypeSchema> {
        self.worker().type_registry()?.schema(identifier)
    }
}
