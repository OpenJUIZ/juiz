//! リポジトリにある conf の Process に、juiz が読まないキーが無いこと (issue #401)
//!
//! `publishes` / `subscribes` を `publish` / `subscribe` と書いた conf があり、Topic が黙って
//! 作られていなかった。知らないキーは起動時に警告するようにしたが、リポジトリの conf は
//! このテストで書き間違いを見つける。

use juiz_core::prelude::*;
use juiz_sdk::utils::yaml_conf_load::yaml_conf_load;
use std::path::{Path, PathBuf};

fn collect_confs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if name == "target" || name.starts_with('.') || name == "node_modules" {
                continue;
            }
            collect_confs(&path, out);
        } else if name.ends_with(".conf") {
            out.push(path);
        }
    }
}

/// conf の中の Process の書き方 (`processes` と、Container / CompositeContainer の `processes`)
fn process_values(conf: &Value) -> Vec<&Value> {
    let mut values = Vec::new();
    if let Some(ps) = conf.get("processes").and_then(|v| v.as_array()) {
        values.extend(ps.iter());
    }
    for key in ["containers", "composite_containers"] {
        for c in conf
            .get(key)
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            if let Some(ps) = c.get("processes").and_then(|v| v.as_array()) {
                values.extend(ps.iter());
            }
        }
    }
    values
}

#[test]
fn repository_confs_have_no_unknown_process_keys() -> JuizResult<()> {
    let mut confs = Vec::new();
    collect_confs(Path::new(".."), &mut confs);
    confs.sort();
    assert!(!confs.is_empty(), "conf が 1 つも見つからない");

    let mut errors = Vec::new();
    for path in confs.iter() {
        let conf = match yaml_conf_load(path.display().to_string()) {
            Ok(v) => v,
            Err(_) => continue, // System の conf でないもの (YAML でないもの) は対象外
        };
        for p in process_values(&conf) {
            let unknown = ProcessManifest::unknown_conf_keys(p);
            if !unknown.is_empty() {
                errors.push(format!("{}: {}", path.display(), unknown.join(", ")));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "知らないキーがある conf:\n{}",
        errors.join("\n")
    );
    Ok(())
}

/// リポジトリにある conf は、どれも [`SystemConfig`] で読めて、JSON に戻すと同じになる (issue #754)。
/// SystemConfig は conf のキーを変えず、知らない項目も落とさない
#[test]
fn repository_confs_round_trip_through_system_config() -> JuizResult<()> {
    let mut confs = Vec::new();
    collect_confs(Path::new(".."), &mut confs);
    confs.sort();

    let mut errors = Vec::new();
    let mut checked = 0;
    for path in confs.iter() {
        let conf = match yaml_conf_load(path.display().to_string()) {
            Ok(v) if v.is_object() => v,
            _ => continue, // System の conf でないもの (YAML でないもの) は対象外
        };
        match SystemConfig::try_from(&conf).and_then(|c| c.to_value()) {
            Ok(v) => {
                if without_empty_arrays(&conf) != v {
                    errors.push(format!("{}: changed to {v}", path.display()));
                }
            }
            Err(e) => errors.push(format!("{}: {e:#}", path.display())),
        }
        checked += 1;
    }
    assert!(checked > 0, "conf が 1 つも見つからない");
    assert!(errors.is_empty(), "SystemConfig で読めない conf:\n{}", errors.join("\n"));
    Ok(())
}

/// SystemConfig は空の配列の項目を JSON に書かない (書かなくても意味は同じ)
fn without_empty_arrays(conf: &Value) -> Value {
    let mut v = conf.clone();
    if let Some(map) = v.as_object_mut() {
        map.retain(|_, x| !x.as_array().is_some_and(|a| a.is_empty()));
    }
    v
}

/// [`System::from_config`] で作った System の EC と、[`System::config`] で読み戻す conf (issue #754)
#[test]
fn system_from_config_and_back() -> JuizResult<()> {
    crate::common::logger::init();
    let mut config = SystemConfig::new("system_config_test");
    // 組み込みの EC の Factory は plugins を読むときに登録する (これまでどおり)
    config.plugins = Some(jvalue!({}));
    config.set_option("http_broker", jvalue!({"start": false}))?;
    config.ecs.push(ExecutionContextConfig::new(
        ExecutionContextManifest::new("TimerEC")
            .name("timer0")
            .with("rate", 10.0),
    ));
    System::from_config(&config)?
        .setup()?
        .run_and_do_once(|system| {
            let read = system.config()?;
            assert_eq!(read.name.as_deref(), Some("system_config_test"));
            assert_eq!(read.ecs, config.ecs);
            let ids = system.core_broker().lock()?.ec_list(false)?;
            assert_eq!(ids, vec!["core://core/execution_context/timer0::TimerEC"]);
            let p = system.core_broker().lock()?.ec_profile(&ids[0])?;
            assert_eq!(p.extra["rate"], jvalue!(10.0));
            assert_eq!(p.state, ExecutionContextState::STOPPED);
            Ok(())
        })
}
