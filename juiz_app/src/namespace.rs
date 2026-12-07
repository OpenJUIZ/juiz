//! コマンドラインのネームスペース指定 (issue #151)
//!
//! - `juiz -f robot.conf --namespace robot1` で conf の既定ネームスペースを差し替える
//! - `juiz process list --namespace robot1` などの絞り込みと表は display::list

use juiz_core::anyhow::anyhow;
use juiz_core::prelude::*;
use juiz_sdk::identifier::validate_namespace;

/// 先頭の `/` を外して検査したネームスペース。
pub(crate) fn checked_namespace(namespace: &str) -> JuizResult<String> {
    let namespace = namespace.strip_prefix('/').unwrap_or(namespace);
    validate_namespace(namespace)?;
    Ok(namespace.to_owned())
}

/// conf のトップレベル `namespace`(System の既定ネームスペース)を `namespace` で置き換える。
///
/// `None` なら conf のまま。`/` や空文字はルートになる。
/// オブジェクトごとの `namespace` は今までどおり、ここで決めた既定ネームスペースから解決される。
pub(crate) fn override_namespace(manifest: Value, namespace: Option<&str>) -> JuizResult<Value> {
    let Some(namespace) = namespace else {
        return Ok(manifest);
    };
    let namespace = checked_namespace(namespace)?;
    let mut manifest = manifest;
    match manifest.as_object_mut() {
        Some(map) => {
            map.insert("namespace".to_owned(), jvalue!(namespace));
        }
        None => {
            return Err(anyhow!(JuizError::InvalidValueError {
                message: format!("system manifest must be an object, but {manifest}"),
            }))
        }
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_namespace_replaces_default_namespace() {
        let m = jvalue!({"name": "s", "namespace": "conf_ns"});
        let m = override_namespace(m, Some("/robot1/arm")).unwrap();
        assert_eq!(m["namespace"], jvalue!("robot1/arm"));
        let m = override_namespace(m, Some("/")).unwrap();
        assert_eq!(m["namespace"], jvalue!(""));
        let m = override_namespace(jvalue!({"name": "s"}), None).unwrap();
        assert!(m.get("namespace").is_none());
    }

    #[test]
    fn override_namespace_rejects_invalid_namespace() {
        for ns in ["robot1:x", "a|b", "a//b", "robot1/"] {
            assert!(
                override_namespace(jvalue!({}), Some(ns)).is_err(),
                "{ns} should be rejected"
            );
        }
    }
}
