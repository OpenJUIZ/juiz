//! `juiz container model`・`juiz container set-model` (issue #382・#389、仕様 docs/spec/container-model.md §9・§13.2)
//!
//! ```text
//! juiz container model <id> [--info] [-o <出力先>]   # モデル情報を表示する・中身を書き出す
//! juiz container set-model <id> <file> | --clear     # 動いている Container のモデルを差し替える・外す
//! ```
//!
//! BrokerProxy の `container_model_info` / `container_model` を使う。
//! HTTP の BrokerProxy は生のバイト列の経路 (§6.2)、それ以外は JSON の経路 (§6.3) で取る。

use std::path::{Path, PathBuf};

use juiz_core::models::ContainerModelData;
use juiz_core::prelude::*;
use juiz_sdk::anyhow::anyhow;

use super::with_server_proxy;
use crate::model::write_model;
use crate::Args;

/// `juiz container model` の結果
struct ModelOutput {
    /// モデル情報 (`--info` か、`-o` が無いとき)
    info: Option<Value>,
    /// 書き出した先と、書いたモデル (`-o` のとき)
    written: Option<(PathBuf, ContainerModelData)>,
}

/// `juiz container model`
pub(crate) fn on_container_model(
    manifest: Value,
    working_dir: &Path,
    args: &Args,
    identifier: &str,
    info: bool,
    output: Option<String>,
) -> JuizResult<()> {
    let out = with_server_proxy(manifest, working_dir, args, |proxy| {
        let info = if output.is_none() || info {
            Some(proxy.container_model_info(identifier)?)
        } else {
            None
        };
        let written = match output.as_deref() {
            Some(out) => {
                let d = ContainerModelData::from_value(&proxy.container_model(identifier)?)?;
                let path = write_model(&d, Path::new(out))?;
                Some((path, d))
            }
            None => None,
        };
        Ok(ModelOutput { info, written })
    })?;
    print!("{}", format_model_output(&out)?);
    Ok(())
}

fn format_model_output(out: &ModelOutput) -> JuizResult<String> {
    let mut s = String::new();
    if let Some(v) = &out.info {
        s.push_str(&format!("{}\n", serde_json::to_string_pretty(v)?));
    }
    if let Some((path, d)) = &out.written {
        s.push_str(&format!(
            "wrote: {} ({} bytes, {})\n",
            path.display(),
            d.data.len(),
            d.info["format"].as_str().unwrap_or_default()
        ));
    }
    Ok(s)
}

/// `juiz container set-model` の引数 (issue #389)
pub(crate) struct SetModelOptions {
    pub file: Option<String>,
    pub clear: bool,
    pub format: Option<String>,
    pub scale: Option<f64>,
    pub up_axis: Option<String>,
    pub color: Option<String>,
}

/// `juiz container set-model` の送る値 (`container/set_model` の `model`、container-model.md §13.2)。
/// ファイルの中身を base64 にして送る (パスは送らない)
pub(crate) fn set_model_value(o: &SetModelOptions) -> JuizResult<Value> {
    use base64::Engine;
    if o.clear {
        return Ok(Value::Null);
    }
    let Some(file) = o.file.as_deref() else {
        return Err(anyhow!("give a model file, or --clear to remove the model"));
    };
    let path = Path::new(file);
    let data = std::fs::read(path)
        .map_err(|e| anyhow!("can not read the model file '{file}': {e}"))?;
    let mut v = serde_json::Map::new();
    v.insert(
        "data".to_owned(),
        jvalue!(base64::engine::general_purpose::STANDARD.encode(&data)),
    );
    if let Some(name) = path.file_name() {
        v.insert("file_name".to_owned(), jvalue!(name.to_string_lossy()));
    }
    if let Some(f) = &o.format {
        v.insert("format".to_owned(), jvalue!(f));
    }
    if let Some(s) = o.scale {
        v.insert("scale".to_owned(), jvalue!(s));
    }
    if let Some(a) = &o.up_axis {
        v.insert("up_axis".to_owned(), jvalue!(a));
    }
    if let Some(c) = &o.color {
        v.insert("color".to_owned(), jvalue!(c));
    }
    Ok(Value::Object(v))
}

/// `juiz container set-model` (issue #389)。差し替えた後のモデル情報を表示する
pub(crate) fn on_container_set_model(
    manifest: Value,
    working_dir: &Path,
    args: &Args,
    identifier: &str,
    options: SetModelOptions,
) -> JuizResult<()> {
    let value = set_model_value(&options)?;
    let v = with_server_proxy(manifest, working_dir, args, |proxy| {
        proxy.container_set_model(identifier, &value)
    })?;
    println!("{}", serde_json::to_string_pretty(&v)?);
    Ok(())
}
