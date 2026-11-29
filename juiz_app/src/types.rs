//! `juiz type` サブコマンド: 実行中の juiz の型の登録所を見る (issue #197、仕様 docs/spec/datatype.md §23)
//!
//! ```text
//! juiz type list [--long]                                # 登録している名前付き型の識別子 (--long は表)
//! juiz type show robot.geometry.Pose2D                   # 型を JIDL の宣言で表示
//! juiz type show robot.geometry.Pose2D --avro            # .avsc (それだけで完結した Avro のスキーマ)
//! juiz type show robot.geometry.Pose2D --json-schema     # 辞書の表し方の JSON Schema
//! ```
//!
//! 型の登録所は Process・ContainerProcess の Factory の manifest から集めたもの (仕様 §19.4)。
//! 識別子は `<完全名>@sha256:…` か、同じ完全名の型が 1 つだけなら完全名だけでよい。

use std::path::Path;

use clap::Subcommand;
use juiz_core::prelude::*;
use juiz_core::types::TypeEntry;
use juiz_sdk::anyhow::anyhow;

use crate::Args;

#[derive(Debug, Subcommand, Clone)]
pub(crate) enum TypeSubCommands {
    /// List the named types (records and enums) that the Processes use
    #[clap(arg_required_else_help = false)]
    List {
        #[arg(
            long = "long",
            help = "Show kind, short identifier and the Processes that use each type"
        )]
        long: bool,
    },

    /// Show a type as JIDL declarations
    #[clap(arg_required_else_help = true)]
    Show {
        #[arg(help = "Type identifier (<full name>@sha256:..., or the full name only)")]
        identifier: String,

        #[arg(
            long = "avro",
            help = "Print the Avro schema (.avsc) instead",
            conflicts_with = "json_schema"
        )]
        avro: bool,

        #[arg(
            long = "json-schema",
            help = "Print the JSON Schema of the dictionary form instead"
        )]
        json_schema: bool,
    },
}

pub(crate) fn on_type(
    manifest: Value,
    working_dir: &Path,
    subcommand: TypeSubCommands,
    args: Args,
) -> JuizResult<()> {
    let server = args.server.clone();
    System::new(manifest)?
        .set_working_dir(working_dir)
        .start_http_broker(args.start_http_broker)
        .setup()?
        .run_and_do_once(|system| {
            let proxy = crate::composite::server_proxy(system, &server)?;
            let proxy = juiz_borrow(&proxy)?;
            match subcommand {
                TypeSubCommands::List { long } => {
                    println!("{}", format_type_list(&proxy.type_list()?, long)?);
                    Ok(())
                }
                TypeSubCommands::Show {
                    identifier,
                    avro,
                    json_schema,
                } => {
                    let schema = proxy.type_schema(&identifier)?;
                    let entry = proxy
                        .type_list()?
                        .into_iter()
                        .find(|e| e.identifier == schema.identifier());
                    println!(
                        "{}",
                        format_type_show(&schema, entry.as_ref(), avro, json_schema)?
                    );
                    Ok(())
                }
            }
        })
}

/// `juiz idl export-ros2 --from-system`: 動いている juiz の型の登録所の型を ROS 2 のパッケージに書き出す
/// (ros2-broker.md §7.9、#670)
pub(crate) fn on_export_ros2_from_system(
    manifest: Value,
    working_dir: &Path,
    export: juiz_idl::cli::ExportRos2Args,
    args: Args,
) -> JuizResult<()> {
    let server = args.server.clone();
    System::new(manifest)?
        .set_working_dir(working_dir)
        .start_http_broker(args.start_http_broker)
        .setup()?
        .run_and_do_once(|system| {
            let proxy = crate::composite::server_proxy(system, &server)?;
            let proxy = juiz_borrow(&proxy)?;
            let mut types = Vec::new();
            for e in proxy
                .type_list()?
                .into_iter()
                .filter(|e| e.kind == "record")
            {
                let schema = proxy.type_schema(&e.identifier)?;
                types.push(schema.validate().map_err(|e| anyhow!(JuizError::from(e)))?);
            }
            let services = if export.services { system_service_specs(&*proxy)? } else { vec![] };
            juiz_idl::cli::run_export_ros2_types_and_services(&export, &types, &services)
                .map_err(|e| anyhow!("{e}"))?;
            Ok(())
        })
}

/// `--from-system --services`: 動いている System の Process・ContainerProcess の型 (同じ型は 1 つ) をサービスにする
/// (ros2-broker.md §17.4、#673)。ROS 2 から取り込んだ Process (language が ros2) と、型の決まらない引数・戻り値を
/// 持つ Process は書かずに知らせる
fn system_service_specs(
    proxy: &dyn BrokerProxy,
) -> JuizResult<Vec<juiz_idl::ros2::Ros2ServiceSpec>> {
    use juiz_sdk::types::DataType;
    let mut profiles = Vec::new();
    for id in proxy.process_list(true, None)? {
        profiles.push(proxy.process_profile(&id)?);
    }
    for id in proxy.container_process_list(true, None)? {
        profiles.push(proxy.container_process_profile(&id)?);
    }
    let mut out: Vec<juiz_idl::ros2::Ros2ServiceSpec> = Vec::new();
    for p in profiles {
        let m = p.into_manifest();
        if m.language == "ros2" || out.iter().any(|s| s.type_name == m.type_name) {
            continue;
        }
        let skip = |why: String| eprintln!("process type '{}' is not written as a service: {why}", m.type_name);
        let output = match m.output_schema.as_ref().map(|s| s.validate()) {
            Some(Ok(t)) => t,
            Some(Err(e)) => {
                skip(e.to_string());
                continue;
            }
            None => {
                skip("the return value has no type".to_owned());
                continue;
            }
        };
        let mut arguments = Vec::new();
        for a in m.arguments.iter() {
            match a.effective_schema().map(|s| s.validate()) {
                Some(Ok(t)) => arguments.push((a.name.clone(), t)),
                Some(Err(e)) => {
                    skip(format!("argument '{}': {e}", a.name));
                    break;
                }
                None => {
                    skip(format!("argument '{}' has no type", a.name));
                    break;
                }
            }
        }
        if arguments.len() != m.arguments.len() {
            continue;
        }
        if output == DataType::Image || arguments.iter().any(|(_, t)| *t == DataType::Image) {
            skip("images are not carried by services".to_owned());
            continue;
        }
        out.push(juiz_idl::ros2::Ros2ServiceSpec { type_name: m.type_name.clone(), arguments, output });
    }
    Ok(out)
}

/// `juiz idl import-ros2 --from-system`: 動いている juiz の型の登録所の、ROS 2 ブローカーが取り込んだ型
/// (ros2.<package>.msg) を .jidl に書き出す (ros2-broker.md §7.7、#671)
pub(crate) fn on_import_ros2_from_system(
    manifest: Value,
    working_dir: &Path,
    import: juiz_idl::cli::ImportRos2Args,
    args: Args,
) -> JuizResult<()> {
    let server = args.server.clone();
    System::new(manifest)?
        .set_working_dir(working_dir)
        .start_http_broker(args.start_http_broker)
        .setup()?
        .run_and_do_once(|system| {
            let proxy = crate::composite::server_proxy(system, &server)?;
            let proxy = juiz_borrow(&proxy)?;
            let mut types = Vec::new();
            for e in proxy
                .type_list()?
                .into_iter()
                .filter(|e| e.kind == "record")
            {
                let schema = proxy.type_schema(&e.identifier)?;
                types.push(schema.validate().map_err(|e| anyhow!(JuizError::from(e)))?);
            }
            juiz_idl::cli::run_import_ros2_types(&import, &types).map_err(|e| anyhow!("{e}"))?;
            Ok(())
        })
}

/// `juiz idl export-ros2` (ファイルから)。.juizapp は types/ の .jidl・.avsc を一時ディレクトリに出して読む
pub(crate) fn run_export_ros2_files(export: &juiz_idl::cli::ExportRos2Args) -> JuizResult<()> {
    let tmp = std::env::temp_dir().join(format!(
        "juiz-export-ros2-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let result = (|| -> JuizResult<()> {
        let mut files = Vec::new();
        let mut import_dirs = export.import_dirs.clone();
        for (i, f) in export.files.iter().enumerate() {
            if f.extension().is_none_or(|e| e != "juizapp") {
                files.push(f.clone());
                continue;
            }
            let dir = tmp.join(i.to_string());
            let found = extract_package_types(f, &dir)?;
            if found.is_empty() {
                return Err(anyhow!(
                    "{} has no types (.jidl or .avsc under types/)",
                    f.display()
                ));
            }
            import_dirs.push(dir.join("types"));
            files.extend(found);
        }
        let load = juiz_idl::LoadOptions { import_dirs }.with_env_import_path();
        let model = juiz_idl::load_files_with(&files, &load).map_err(|e| anyhow!("{e}"))?;
        juiz_idl::cli::run_export_ros2_types(export, &model.types).map_err(|e| anyhow!("{e}"))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// .juizapp の types/ の .jidl・.avsc を `dir` の下に出す。出したファイルを返す
fn extract_package_types(file: &Path, dir: &Path) -> JuizResult<Vec<std::path::PathBuf>> {
    use std::io::Read;
    let (mut zip, _manifest) = crate::package::run::open_package(file)?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let is_type = name.starts_with("types")
            && name.extension().is_some_and(|e| e == "jidl" || e == "avsc");
        if !is_type || entry.is_dir() {
            continue;
        }
        let path = dir.join(&name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        std::fs::write(&path, data)?;
        out.push(path);
    }
    out.sort();
    Ok(out)
}

/// `juiz type list` の出力。`long` でなければ識別子の JSON 配列 (他の list と同じ)
pub(crate) fn format_type_list(entries: &[TypeEntry], long: bool) -> JuizResult<String> {
    if !long {
        let ids: Vec<&str> = entries.iter().map(|e| e.identifier.as_str()).collect();
        return Ok(serde_json::to_string(&ids)?);
    }
    let rows: Vec<[String; 4]> = entries
        .iter()
        .map(|e| {
            [
                e.name.clone(),
                e.kind.clone(),
                e.short_identifier.clone(),
                e.used_by.join(","),
            ]
        })
        .collect();
    let header = ["NAME", "KIND", "SHORT_ID", "USED_BY"].map(|s| s.to_owned());
    let mut widths = header.clone().map(|h| h.chars().count());
    for r in rows.iter() {
        for (w, c) in widths.iter_mut().zip(r.iter()) {
            *w = (*w).max(c.chars().count());
        }
    }
    let line = |r: &[String; 4]| {
        let mut s = String::new();
        for (i, c) in r.iter().enumerate() {
            if i + 1 == r.len() {
                s.push_str(c);
            } else {
                s.push_str(c);
                s.push_str(&" ".repeat(widths[i] - c.chars().count() + 2));
            }
        }
        s.trim_end().to_owned()
    };
    let mut out = vec![line(&header)];
    out.extend(rows.iter().map(line));
    Ok(out.join("\n"))
}

/// `juiz type show` の出力
pub(crate) fn format_type_show(
    schema: &TypeSchema,
    entry: Option<&TypeEntry>,
    avro: bool,
    json_schema: bool,
) -> JuizResult<String> {
    if avro {
        return Ok(serde_json::to_string_pretty(&schema.avro)?);
    }
    let data_type = schema.validate().map_err(|e| anyhow!(JuizError::from(e)))?;
    if json_schema {
        return Ok(serde_json::to_string_pretty(&juiz_idl::json_schema_of(
            &data_type,
        ))?);
    }
    let mut out = format!("// {}\n", schema.identifier());
    if let Some(e) = entry {
        if !e.used_by.is_empty() {
            out.push_str(&format!("// used by: {}\n", e.used_by.join(", ")));
        }
    }
    out.push_str(&juiz_idl::to_jidl(&data_type));
    Ok(out.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use juiz_sdk::types::{DataType, EnumType, RecordField, RecordType};

    fn pose() -> DataType {
        let mode =
            DataType::Enum(EnumType::new("a.b", "Mode", &["Idle", "Run"]).default_symbol("Idle"));
        DataType::Record(
            RecordType::new("a.b", "Pose")
                .doc("姿勢")
                .field(
                    RecordField::new("x", DataType::Double)
                        .default_value(jvalue!(0.0))
                        .unwrap(),
                )
                .field(RecordField::new("mode", mode)),
        )
    }

    fn entry(schema: &TypeSchema, used_by: &[&str]) -> TypeEntry {
        TypeEntry {
            identifier: schema.identifier(),
            name: schema.name.clone(),
            fingerprint: schema.fingerprint.clone(),
            short_identifier: schema.short_identifier(),
            kind: "record".to_owned(),
            used_by: used_by.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn list_short_and_long() {
        let s = TypeSchema::from_data_type(&pose()).unwrap();
        let entries = vec![entry(&s, &["move_to", "get_pose"])];
        assert_eq!(
            format_type_list(&entries, false).unwrap(),
            format!("[\"{}\"]", s.identifier())
        );
        let long = format_type_list(&entries, true).unwrap();
        let lines: Vec<&str> = long.lines().collect();
        assert!(lines[0].starts_with("NAME      KIND    SHORT_ID"), "{long}");
        assert!(lines[1].starts_with("a.b.Pose  record  Pose@"), "{long}");
        assert!(lines[1].ends_with("move_to,get_pose"), "{long}");
    }

    #[test]
    fn show_as_jidl_avro_and_json_schema() {
        let s = TypeSchema::from_data_type(&pose()).unwrap();
        let text = format_type_show(&s, Some(&entry(&s, &["move_to"])), false, false).unwrap();
        assert!(
            text.starts_with(&format!(
                "// {}\n// used by: move_to\nnamespace a.b;\n",
                s.identifier()
            )),
            "{text}"
        );
        assert!(
            text.contains("/** 姿勢 */\nrecord Pose {\n  double x = 0.0;\n  Mode mode;\n}"),
            "{text}"
        );
        assert!(text.contains("enum Mode { Idle, Run } = Idle;"), "{text}");
        let avro: Value =
            serde_json::from_str(&format_type_show(&s, None, true, false).unwrap()).unwrap();
        assert_eq!(avro, s.avro);
        let js: Value =
            serde_json::from_str(&format_type_show(&s, None, false, true).unwrap()).unwrap();
        assert_eq!(js["title"], "a.b.Pose");
        assert_eq!(js["$defs"]["a.b.Mode"]["enum"], jvalue!(["Idle", "Run"]));
    }

    /// .juizapp の types/ の型から ROS 2 のパッケージを書く (#670)
    #[test]
    fn export_ros2_from_a_package() {
        use crate::package::run::tests::{tmp, write_pkg, HEAD};
        let dir = tmp("export_ros2");
        let pkg = dir.join("app-0.1.0.juizapp");
        let common: &[u8] = b"namespace acme.common;\nrecord Wheel { double speed = 0.0; }\n";
        let robot: &[u8] =
            b"namespace acme.robot;\nimport idl \"../common/wheel.jidl\";\nrecord Status { array<acme.common.Wheel> wheels = []; }\n";
        write_pkg(
            &pkg,
            HEAD,
            &[
                ("app.conf", b"name: app\n"),
                ("types/common/wheel.jidl", common),
                ("types/robot/status.jidl", robot),
            ],
            None,
        );
        let out = dir.join("out");
        let args = juiz_idl::cli::ExportRos2Args {
            files: vec![pkg.clone()],
            from_system: false,
            out_dir: out.clone(),
            types: vec!["acme.robot.Status".into()],
            import_dirs: vec![],
            no_std_map: false,
            renames: vec![],
            maps: vec![],
            include_ros2: false,
            pkg_version: "0.1.0".into(),
            maintainer: "juiz <nobody@example.com>".into(),
            license: "TODO".into(),
            services: false,
        };
        run_export_ros2_files(&args).unwrap();
        let status = std::fs::read_to_string(out.join("acme_robot_msgs/msg/Status.msg")).unwrap();
        assert!(
            status.contains("acme_common_msgs/Wheel[] wheels"),
            "{status}"
        );
        assert!(out.join("acme_common_msgs/msg/Wheel.msg").exists());
        // 型の無いパッケージはエラー
        let empty = dir.join("empty-0.1.0.juizapp");
        write_pkg(&empty, HEAD, &[("app.conf", b"name: app\n")], None);
        let e = run_export_ros2_files(&juiz_idl::cli::ExportRos2Args {
            files: vec![empty],
            ..args
        })
        .unwrap_err()
        .to_string();
        assert!(e.contains("has no types"), "{e}");
    }
}
