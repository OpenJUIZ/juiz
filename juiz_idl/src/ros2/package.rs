//! juiz の型 → ROS 2 のメッセージのパッケージ (`juiz idl export-ros2`、ros2-broker.md §7.9、ROS 2 ブローカー Step 5 #670)
//!
//! [`export_ros2`] の作る `.msg` の文を、ROS 2 のパッケージ (`<pkg>/package.xml`・`<pkg>/CMakeLists.txt`・
//! `<pkg>/msg/<Name>.msg`) にまとめる。colcon でビルドしたときの型ハッシュ (RIHS01) は、ブローカーが同じ型の
//! Topic に付けるものと同じになる (どちらも [`export_ros2`] の文から作るため)。
//!
//! - ROS 2 の標準メッセージ (std_map) と、取り込んだ型 (`ros2.<pkg>.msg`、元のパッケージが ROS 2 の側にある) と、
//!   [`Ros2ExportOptions::names`] に書いた型は書き出さず、参照するパッケージの依存にだけ入れる。
//! - 渡した型を全部書き出すときは、juiz_std と `ros2.*` の型を起点にしない (参照されれば書く)。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use juiz_types::DataType;

use super::{export_ros2, export_ros2_service, Ros2ExportOptions, Ros2Message, Ros2ServiceSpec, ROS2_NAMESPACE};
use crate::{GeneratedFile, IdlError};

/// パッケージの書き出し方
#[derive(Clone, Debug)]
pub struct Ros2PackageOptions {
    /// 型の名前と置き換え ([`export_ros2`] と同じ)
    pub export: Ros2ExportOptions,
    /// 取り込んだ型 (`ros2.<pkg>.msg`) の .msg も書く。既定では元のパッケージがあるものとして書かない
    pub include_ros2: bool,
    /// package.xml の version
    pub version: String,
    /// package.xml の maintainer (`名前 <メール>`)
    pub maintainer: String,
    /// package.xml の license
    pub license: String,
}

impl Default for Ros2PackageOptions {
    fn default() -> Self {
        Self {
            export: Ros2ExportOptions::default(),
            include_ros2: false,
            version: "0.0.0".to_owned(),
            maintainer: "juiz <nobody@example.com>".to_owned(),
            license: "TODO".to_owned(),
        }
    }
}

/// 書き出しの結果
#[derive(Clone, Debug, Default)]
pub struct Ros2Packages {
    /// 書くファイル (`<pkg>/package.xml`・`<pkg>/CMakeLists.txt`・`<pkg>/msg/<Name>.msg`)
    pub files: Vec<GeneratedFile>,
    /// 書いたメッセージ (パッケージ名・型の名前の順)
    pub messages: Vec<Ros2Message>,
    /// 書いたサービス (ROS の型 → Process の型の名前、ros2-broker.md §17.4)
    pub services: BTreeMap<String, String>,
    /// 渡した型の ROS の型 (juiz の完全名 → `pkg/msg/Name`)。書き出さなかった型 (標準メッセージなど) も入る
    pub ros_types: BTreeMap<String, String>,
    /// ROS の型にできなかった型 (全部を書き出すときは書かずに進む) の理由
    pub warnings: Vec<String>,
}

/// 書き出しの起点にする型か (全部を書き出すとき)。juiz_std と取り込んだ型は、参照されたときだけ書く
fn is_root(t: &DataType) -> bool {
    let Some(full) = t.full_name() else {
        return false;
    };
    matches!(t, DataType::Record(_))
        && !full.starts_with("juiz_std.")
        && !full.starts_with(&format!("{ROS2_NAMESPACE}."))
}

/// `types` のレコードを ROS 2 のパッケージにする。`strict` なら、ROS の型にできない型があればエラーにする
/// (偽なら warnings に書いて残りを書き出す)。`types` が空・レコードが無いときは、渡した型を全部書き出す起点が無いのでエラー
pub fn export_ros2_packages(
    types: &[DataType],
    options: &Ros2PackageOptions,
    strict: bool,
) -> Result<Ros2Packages, IdlError> {
    export_ros2_packages_with_services(types, &[], options, strict)
}

/// [`export_ros2_packages`] に、Process の型から作るサービス (`<pkg>/srv/<Name>.srv`、ros2-broker.md §17.4) を足したもの。
/// `services` が空でなければ、`types` は空でもよい (サービスの引数・戻り値が参照する型を書く)
pub fn export_ros2_packages_with_services(
    types: &[DataType],
    services: &[Ros2ServiceSpec],
    options: &Ros2PackageOptions,
    strict: bool,
) -> Result<Ros2Packages, IdlError> {
    let mut out = Ros2Packages::default();
    let mut owners: HashMap<String, String> = HashMap::new();
    let mut by_package: BTreeMap<String, BTreeMap<String, Ros2Message>> = BTreeMap::new();
    // パッケージ → サービスの名前 → (Process の型の名前, .srv の文)
    let mut srv_by_package: BTreeMap<String, BTreeMap<String, (String, String)>> = BTreeMap::new();
    let roots: Vec<&DataType> = if strict {
        types.iter().collect()
    } else {
        types.iter().filter(|t| is_root(t)).collect()
    };
    for s in services {
        let ex = match export_ros2_service(s, &options.export) {
            Ok(ex) => ex,
            Err(e) if !strict => {
                out.warnings.push(format!("process type '{}' is not exported: {e}", s.type_name));
                continue;
            }
            Err(e) => return Err(e),
        };
        let (package, name) = split_ros_type(&ex.ros_type);
        let srvs = srv_by_package.entry(package.to_owned()).or_default();
        if let Some((other, _)) = srvs.get(name) {
            if other != &s.type_name {
                return Err(IdlError::Generate {
                    message: format!(
                        "the process types '{other}' and '{}' are both '{}' in ROS 2. Rename one of them",
                        s.type_name, ex.ros_type
                    ),
                });
            }
            continue;
        }
        srvs.insert(name.to_owned(), (s.type_name.clone(), ex.text.clone()));
        out.services.insert(ex.ros_type.clone(), s.type_name.clone());
        for m in ex.messages {
            if let Some(other) = owners.get(&m.ros_type) {
                if other != &m.juiz_type {
                    return Err(IdlError::Generate {
                        message: format!(
                            "the types '{other}' and '{}' are both '{}' in ROS 2. Rename one of them",
                            m.juiz_type, m.ros_type
                        ),
                    });
                }
            }
            owners.insert(m.ros_type.clone(), m.juiz_type.clone());
            if !options.include_ros2 && m.juiz_type.starts_with(&format!("{ROS2_NAMESPACE}.")) {
                continue;
            }
            let (package, name) = split_ros_type(&m.ros_type);
            by_package.entry(package.to_owned()).or_default().insert(name.to_owned(), m);
        }
    }
    if roots.is_empty() && srv_by_package.is_empty() {
        return Err(IdlError::Generate {
            message: "no record type to export to ROS 2".to_owned(),
        });
    }
    for t in roots {
        let full = t.full_name().unwrap_or_else(|| t.display_name());
        let ex = match export_ros2(t, &options.export) {
            Ok(ex) => ex,
            Err(e) if !strict => {
                out.warnings.push(format!("'{full}' is not exported: {e}"));
                continue;
            }
            Err(e) => return Err(e),
        };
        // 別々に書き出した型どうしが同じ ROS の型になったら、どちらかを対応表で変えてもらう
        for m in ex.messages.iter() {
            if let Some(other) = owners.get(&m.ros_type) {
                if other != &m.juiz_type {
                    return Err(IdlError::Generate {
                        message: format!(
                            "the types '{other}' and '{}' are both '{}' in ROS 2. Rename one of them",
                            m.juiz_type, m.ros_type
                        ),
                    });
                }
            }
        }
        out.ros_types.insert(full, ex.ros_type.clone());
        for m in ex.messages {
            owners.insert(m.ros_type.clone(), m.juiz_type.clone());
            if !options.include_ros2 && m.juiz_type.starts_with(&format!("{ROS2_NAMESPACE}.")) {
                continue;
            }
            let (package, name) = split_ros_type(&m.ros_type);
            by_package
                .entry(package.to_owned())
                .or_default()
                .insert(name.to_owned(), m);
        }
    }
    if by_package.is_empty() && out.ros_types.is_empty() && srv_by_package.is_empty() {
        return Err(IdlError::Generate {
            message: format!(
                "no type could be exported to ROS 2 ({})",
                out.warnings.join("; ")
            ),
        });
    }
    for package in srv_by_package.keys() {
        by_package.entry(package.clone()).or_default();
    }
    for (package, messages) in by_package {
        let srvs = srv_by_package.remove(&package).unwrap_or_default();
        let mut depends = BTreeSet::new();
        for text in messages.values().map(|m| &m.text).chain(srvs.values().map(|(_, t)| t)) {
            for d in message_depends(text) {
                if d != package {
                    depends.insert(d);
                }
            }
        }
        let mut interfaces: Vec<String> = messages.keys().map(|n| format!("msg/{n}.msg")).collect();
        interfaces.extend(srvs.keys().map(|n| format!("srv/{n}.srv")));
        let processes: Vec<&str> = srvs.values().map(|(p, _)| p.as_str()).collect();
        out.files.push(GeneratedFile {
            path: format!("{package}/package.xml").into(),
            contents: package_xml(&package, &depends, &messages, &processes, options),
        });
        out.files.push(GeneratedFile {
            path: format!("{package}/CMakeLists.txt").into(),
            contents: cmake_lists(&package, &depends, &interfaces),
        });
        for (name, (_, text)) in srvs.iter() {
            out.files.push(GeneratedFile {
                path: format!("{package}/srv/{name}.srv").into(),
                contents: text.clone(),
            });
        }
        for (name, m) in messages {
            out.files.push(GeneratedFile {
                path: format!("{package}/msg/{name}.msg").into(),
                contents: m.text.clone(),
            });
            out.messages.push(m);
        }
    }
    Ok(out)
}

fn split_ros_type(ros_type: &str) -> (&str, &str) {
    let mut parts = ros_type.split('/');
    let package = parts.next().unwrap_or_default();
    let name = parts.last().unwrap_or_default();
    (package, name)
}

/// .msg の文が参照するほかのパッケージ (`pkg/Name` の pkg)
pub fn message_depends(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(ty) = line.split_whitespace().next() else {
            continue;
        };
        let ty = ty.split(['[', '<']).next().unwrap_or_default();
        if let Some((package, _)) = ty.split_once('/') {
            out.insert(package.to_owned());
        }
    }
    out
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `名前 <メール>` を分ける。メールが無ければ nobody@example.com
fn maintainer_parts(s: &str) -> (String, String) {
    match (s.find('<'), s.rfind('>')) {
        (Some(a), Some(b)) if a < b => (s[..a].trim().to_owned(), s[a + 1..b].trim().to_owned()),
        _ => (s.trim().to_owned(), "nobody@example.com".to_owned()),
    }
}

fn package_xml(
    package: &str,
    depends: &BTreeSet<String>,
    messages: &BTreeMap<String, Ros2Message>,
    processes: &[&str],
    options: &Ros2PackageOptions,
) -> String {
    let (name, email) = maintainer_parts(&options.maintainer);
    let sources: BTreeSet<&str> = messages.values().map(|m| m.juiz_type.as_str()).collect();
    let mut s = String::new();
    s.push_str("<?xml version=\"1.0\"?>\n");
    s.push_str("<?xml-model href=\"http://download.ros.org/schema/package_format3.xsd\" schematypens=\"http://www.w3.org/2001/XMLSchema\"?>\n");
    s.push_str("<!-- made by juiz idl export-ros2 (docs/spec/ros2-broker.md 7.9). Run it again when the juiz types change -->\n");
    s.push_str("<package format=\"3\">\n");
    s.push_str(&format!("  <name>{package}</name>\n"));
    s.push_str(&format!(
        "  <version>{}</version>\n",
        xml_escape(&options.version)
    ));
    let mut what = Vec::new();
    if !sources.is_empty() {
        what.push(format!("messages of the juiz types {}", sources.into_iter().collect::<Vec<_>>().join(", ")));
    }
    if !processes.is_empty() {
        what.push(format!("services of the juiz process types {}", processes.join(", ")));
    }
    s.push_str(&format!(
        "  <description>ROS 2 {}</description>\n",
        xml_escape(&what.join(" and "))
    ));
    s.push_str(&format!(
        "  <maintainer email=\"{}\">{}</maintainer>\n",
        xml_escape(&email),
        xml_escape(&name)
    ));
    s.push_str(&format!(
        "  <license>{}</license>\n\n",
        xml_escape(&options.license)
    ));
    s.push_str("  <buildtool_depend>ament_cmake</buildtool_depend>\n");
    s.push_str("  <buildtool_depend>rosidl_default_generators</buildtool_depend>\n\n");
    for d in depends {
        s.push_str(&format!("  <depend>{d}</depend>\n"));
    }
    if !depends.is_empty() {
        s.push('\n');
    }
    s.push_str("  <exec_depend>rosidl_default_runtime</exec_depend>\n\n");
    s.push_str("  <member_of_group>rosidl_interface_packages</member_of_group>\n\n");
    s.push_str("  <export>\n    <build_type>ament_cmake</build_type>\n  </export>\n");
    s.push_str("</package>\n");
    s
}

fn cmake_lists(package: &str, depends: &BTreeSet<String>, interfaces: &[String]) -> String {
    let mut s = String::new();
    s.push_str("# made by juiz idl export-ros2 (docs/spec/ros2-broker.md 7.9). Run it again when the juiz types change\n");
    s.push_str("cmake_minimum_required(VERSION 3.8)\n");
    s.push_str(&format!("project({package})\n\n"));
    s.push_str("find_package(ament_cmake REQUIRED)\n");
    s.push_str("find_package(rosidl_default_generators REQUIRED)\n");
    for d in depends {
        s.push_str(&format!("find_package({d} REQUIRED)\n"));
    }
    s.push_str("\nrosidl_generate_interfaces(${PROJECT_NAME}\n");
    for n in interfaces {
        s.push_str(&format!("  \"{n}\"\n"));
    }
    if !depends.is_empty() {
        s.push_str(&format!(
            "  DEPENDENCIES {}\n",
            depends.iter().cloned().collect::<Vec<_>>().join(" ")
        ));
    }
    s.push_str(")\n\n");
    s.push_str("ament_export_dependencies(rosidl_default_runtime)\n");
    s.push_str("ament_package()\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depends_of_messages() {
        let text = "# geometry_msgs/Twist in a comment\nint32 A=1\ngeometry_msgs/Twist t\nstd_msgs/Header[<=2] h\nFoo foo\nstring<=3 s\n";
        let d: Vec<String> = message_depends(text).into_iter().collect();
        assert_eq!(d, vec!["geometry_msgs", "std_msgs"]);
    }

    #[test]
    fn maintainers() {
        assert_eq!(
            maintainer_parts("Taro <taro@example.org>"),
            ("Taro".to_owned(), "taro@example.org".to_owned())
        );
        assert_eq!(
            maintainer_parts("Taro"),
            ("Taro".to_owned(), "nobody@example.com".to_owned())
        );
    }
}
