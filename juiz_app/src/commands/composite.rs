//! `juiz composite` サブコマンド: 実行中の juiz に Composite を定義する (issue #171)
//!
//! ```text
//! juiz composite create inc_twice.yaml      # Composite の Factory / CompositeContainer を作る
//! juiz composite list [--long]              # 登録済みの Composite の型名 (--long は式の木も)
//! juiz composite info inc_twice             # Factory の manifest と式の木
//! juiz composite destroy inc_twice          # Factory の登録を外す
//! ```
//!
//! 定義のファイルは conf と同じ形の YAML / JSON。Composite 1 件 (`type_name` と `body`) か、
//! `composites:` と `composite_containers:` を持つもの (conf の一部をそのまま渡せる)。
//! CompositeContainer の削除は `juiz container destroy <ID>`。

use std::path::Path;

use clap::Subcommand;
use juiz_core::log;
use juiz_core::prelude::*;
use juiz_core::utils::yaml_conf_load;
use juiz_sdk::{anyhow::anyhow, manifests::CompositeManifest};

use super::{lines_text, with_server_proxy};
use crate::display::composition::{format_composition, slots_lines};
use crate::Args;

#[derive(Debug, Subcommand, Clone)]
pub(crate) enum CompositeSubCommands {
    /// Define Composites (and CompositeContainers) from a YAML / JSON file
    #[clap(arg_required_else_help = true)]
    Create {
        #[arg(help = "Definition file (a Composite, or 'composites:' / 'composite_containers:')")]
        file: String,
    },

    /// List the type names of Composites
    #[clap(arg_required_else_help = false)]
    List {
        #[arg(long = "long", help = "Show the kind and the expression tree")]
        long: bool,
    },

    /// Show the manifest of a Composite
    #[clap(arg_required_else_help = true)]
    Info {
        #[arg(help = "Type name of the Composite")]
        type_name: String,
    },

    /// Destroy (unregister) a Composite
    #[clap(arg_required_else_help = true)]
    Destroy {
        #[arg(help = "Type name of the Composite")]
        type_name: String,
    },
}

pub(crate) fn on_composite(
    manifest: Value,
    working_dir: &Path,
    subcommand: CompositeSubCommands,
    args: Args,
) -> JuizResult<()> {
    with_server_proxy(manifest, working_dir, &args, |proxy| -> JuizResult<()> {
        match subcommand {
            CompositeSubCommands::Create { file } => {
                let (created, error) = composite_create(proxy, &file)?;
                // 途中で失敗しても、それまでに作ったものは表示する
                print!("{}", format_created(&created));
                if let Some(e) = error {
                    return Err(e);
                }
            }
            CompositeSubCommands::List { long } => {
                let names = proxy.composite_list()?;
                if long {
                    let profiles = names
                        .into_iter()
                        .map(|name| {
                            let m = proxy.composite_profile(&name).map_err(|e| e.to_string());
                            (name, m)
                        })
                        .collect::<Vec<_>>();
                    print!("{}", format_composite_list_long(&profiles));
                } else {
                    println!("{}", serde_json::to_string(&names)?);
                }
            }
            CompositeSubCommands::Info { type_name } => {
                let m = proxy.composite_profile(&type_name)?;
                println!("{}", serde_json::to_string_pretty(&m)?);
                print!("{}", composite_lines(&m));
            }
            CompositeSubCommands::Destroy { type_name } => {
                let m = proxy.composite_destroy(&type_name)?;
                println!("destroyed: {}", m.type_name);
            }
        }
        Ok(())
    })
}

/// 定義のファイルを読み、Composite の定義と CompositeContainer の定義に分ける
pub(crate) fn load_definitions(file: &str) -> JuizResult<(Vec<CompositeManifest>, Vec<Value>)> {
    if !Path::new(file).is_file() {
        return Err(anyhow!(JuizError::InvalidArgumentError {
            message: format!("definition file '{file}' is not found"),
        }));
    }
    let v = yaml_conf_load(file.to_owned())?;
    parse_definitions(&v).map_err(|e| e.context(format!("reading '{file}'")))
}

fn parse_definitions(v: &Value) -> JuizResult<(Vec<CompositeManifest>, Vec<Value>)> {
    let invalid = |message: String| anyhow!(JuizError::InvalidArgumentError { message });
    let parse = |i: Option<usize>, c: &Value| {
        serde_json::from_value::<CompositeManifest>(c.clone()).map_err(|e| match i {
            Some(i) => invalid(format!("composites[{i}] is invalid: {e}")),
            None => invalid(format!("Composite definition is invalid: {e}")),
        })
    };
    if v.get("type_name").is_some() {
        return Ok((vec![parse(None, v)?], Vec::new()));
    }
    let array = |key: &str| -> JuizResult<Vec<Value>> {
        match v.get(key) {
            None => Ok(Vec::new()),
            Some(a) => a
                .as_array()
                .cloned()
                .ok_or_else(|| invalid(format!("'{key}' must be an array"))),
        }
    };
    let composites = array("composites")?
        .iter()
        .enumerate()
        .map(|(i, c)| parse(Some(i), c))
        .collect::<JuizResult<Vec<_>>>()?;
    let containers = array("composite_containers")?;
    if composites.is_empty() && containers.is_empty() {
        return Err(invalid(
            "no definition found. Write a Composite ('type_name' and 'body'), or 'composites:' / 'composite_containers:'".to_owned(),
        ));
    }
    Ok((composites, containers))
}

/// `composite create` で作ったもの
pub(crate) enum Created {
    Composite(ProcessManifest),
    Container(ContainerProfile),
}

/// 定義のファイルの Composite と CompositeContainer を作る。
///
/// 作ったものと、途中で失敗したときはそのエラーを返す (ファイルが読めないときは `Err`)。
/// conf と同じく、Composite を配列の順に登録してから CompositeContainer を作る
fn composite_create(
    proxy: &mut dyn BrokerProxy,
    file: &str,
) -> JuizResult<(Vec<Created>, Option<juiz_core::anyhow::Error>)> {
    log::trace!("composite_create({file}) called");
    let (composites, containers) = load_definitions(file)?;
    let mut created = Vec::new();
    for c in composites.iter() {
        match proxy.composite_create(c) {
            Ok(m) => created.push(Created::Composite(m)),
            Err(e) => return Ok((created, Some(e.context(format!("creating Composite '{}'", c.type_name))))),
        }
    }
    for (i, c) in containers.iter().enumerate() {
        match proxy.composite_container_create(c) {
            Ok(p) => created.push(Created::Container(p)),
            Err(e) => return Ok((created, Some(e.context(format!("creating composite_containers[{i}]"))))),
        }
    }
    Ok((created, None))
}

/// `create` の表示。1 つごとに `created: …` と、その下に式の木かスロット
fn format_created(created: &[Created]) -> String {
    let mut s = String::new();
    for c in created {
        match c {
            Created::Composite(m) => {
                s.push_str(&format!("created: {} ({})\n", m.type_name, kind(m)));
                s.push_str(&composite_lines(m));
            }
            Created::Container(p) => {
                let id: String = p.identifier().into();
                s.push_str(&format!("created: {id}\n"));
                s.push_str(&lines_text(slots_lines(p).into_iter().map(|l| format!("  {l}"))));
            }
        }
    }
    s
}

/// `list --long` の表示。型名と種類、その下に式の木。profile が取れなければその理由
fn format_composite_list_long(profiles: &[(String, Result<ProcessManifest, String>)]) -> String {
    let mut s = String::new();
    for (name, m) in profiles {
        match m {
            Ok(m) => {
                s.push_str(&format!("{name}  {}\n", kind(m)));
                s.push_str(&composite_lines(m));
            }
            Err(e) => s.push_str(&format!("{name}  (profile is not available: {e})\n")),
        }
    }
    s
}

/// インスタンスを作るときの種類。スロットを持つ Composite は ContainerProcess になる
fn kind(m: &ProcessManifest) -> &'static str {
    if m.container_type.is_some() {
        "container_process"
    } else {
        "process"
    }
}

/// Composite の式の木を字下げした行 (改行付き)
fn composite_lines(m: &ProcessManifest) -> String {
    match m.composition.as_ref() {
        Some(c) => lines_text(format_composition(c).into_iter().map(|l| format!("  {l}"))),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn composite(type_name: &str) -> Value {
        jvalue!({ "type_name": type_name, "body": { "process": "increment_process" } })
    }

    #[test]
    fn parse_single_composite() {
        let (c, cc) = parse_definitions(&composite("inc1")).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].type_name, "inc1");
        assert!(cc.is_empty());
    }

    #[test]
    fn parse_conf_form() {
        let v = jvalue!({
            "composites": [composite("a"), composite("b")],
            "composite_containers": [{ "name": "cc0", "slots": { "s": "c0" } }],
        });
        let (c, cc) = parse_definitions(&v).unwrap();
        assert_eq!(
            c.iter().map(|c| c.type_name.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert_eq!(cc.len(), 1);
    }

    #[test]
    fn parse_errors() {
        assert!(parse_definitions(&jvalue!({})).is_err());
        assert!(parse_definitions(&jvalue!({ "composites": {} })).is_err());
        let e = parse_definitions(&jvalue!({ "composites": [{ "type_name": "x" }] }))
            .unwrap_err()
            .to_string();
        assert!(e.contains("composites[0]"), "{e}");
    }

    #[test]
    fn load_missing_file() {
        let e = load_definitions("no_such_file.yaml")
            .unwrap_err()
            .to_string();
        assert!(e.contains("no_such_file.yaml"), "{e}");
    }

    #[test]
    fn format_created_and_list() {
        let m: ProcessManifest = serde_json::from_value(jvalue!({
            "type_name": "inc1",
            "composition": { "body": { "process": "increment_process" } },
        }))
        .unwrap();
        let s = format_created(&[Created::Composite(m.clone())]);
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines[0], "created: inc1 (process)");
        assert!(lines.len() > 1 && lines[1].starts_with("  "), "{s}");
        let s = format_composite_list_long(&[
            ("inc1".to_owned(), Ok(m)),
            ("gone".to_owned(), Err("not found".to_owned())),
        ]);
        assert!(s.starts_with("inc1  process\n"), "{s}");
        assert!(s.ends_with("gone  (profile is not available: not found)\n"), "{s}");
        assert_eq!(format_created(&[]), "");
    }
}
