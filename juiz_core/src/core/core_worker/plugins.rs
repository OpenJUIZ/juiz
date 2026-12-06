//! プラグインの読み込み (issue #749 で core_worker.rs から分けた)

use std::{env::current_dir, path::PathBuf};

use juiz_sdk::anyhow::anyhow;

use super::CoreWorker;
use crate::core::system_builder::{
    register_component, register_container_factory, register_container_process_factory,
    register_process_factory,
};
use crate::plugin::JuizObjectPlugin;
use crate::prelude::*;

/// `language` のプラグインを開く。C++・Haskell・Zig は `symbol` の関数で manifest を読む
fn open_plugin(language: &str, filepath: String, symbol: &str) -> JuizResult<JuizObjectPlugin> {
    let path = PathBuf::from(filepath);
    match language {
        "rust" => JuizObjectPlugin::new_rust(path),
        "python" => JuizObjectPlugin::new_python(path),
        "cpp" => JuizObjectPlugin::new_cpp(path, symbol),
        "haskell" => JuizObjectPlugin::new_haskell(path, symbol),
        "zig" => JuizObjectPlugin::new_zig(path, symbol),
        // 以前は panic していた (issue #749)
        _ => Err(anyhow!(JuizError::InvalidValueError {
            message: format!("invalid language '{language}'"),
        })),
    }
}

impl CoreWorker {
    pub fn load_process_factory(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】load_process_factory({language}, {filepath})");
        let plugin = open_plugin(&language, filepath, "manifest")?;
        let pf =
            register_process_factory(self, current_dir().ok(), plugin, "process_factory", None)?;
        let p = pf.lock()?.profile_full()?;
        Ok(p)
    }

    pub fn load_container_factory(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】load_container_factory({language}, {filepath})");
        let plugin = open_plugin(&language, filepath, "manifest")?;
        let cf = register_container_factory(
            self,
            current_dir().ok(),
            plugin,
            "container_factory",
            None,
        )?;
        let p = cf.lock()?.profile_full()?;
        Ok(p)
    }

    pub fn load_container_process_factory(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】load_container_process_factory({language}, {filepath})");
        let plugin = open_plugin(&language, filepath, "manifest")?;
        let cpf = register_container_process_factory(
            self,
            current_dir().ok(),
            plugin,
            "container_process_factory",
            None,
        )?;
        let p = cpf.lock()?.profile_full()?;
        Ok(p)
    }

    pub fn load_component(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<ComponentManifest> {
        log::trace!("【呼出】load_component({language}, {filepath})");
        let plugin = open_plugin(&language, filepath, "component_manifest")?;
        register_component(self, current_dir().ok(), plugin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_language_is_error() {
        assert!(open_plugin("cobol", "x".to_owned(), "manifest").is_err());
    }
}
