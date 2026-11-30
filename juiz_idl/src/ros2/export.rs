//! juiz の型 → ROS 2 の型の記述 (`.msg` の文) (ros2-broker.md §7.1・§7.8、ROS 2 ブローカー Step 4 #669)
//!
//! ROS 2 ブローカー (juiz_ros2_broker) が juiz の Topic を ROS 2 の topic として出すときと、
//! `juiz idl export-ros2` (Step 5、#670) が同じものを使う。書き出した .msg を ROS 2 でビルドしたときの
//! 型ハッシュ (RIHS01) が、ブローカーの出すものと一致するようにするため。
//!
//! - 型の名前は §7.8 の規則。`ros2.<pkg>.msg` の型 (取り込んだ型) は `<pkg>/msg/<Name>` に戻す。
//!   juiz_std の型のうち [`STD_MAP`](super::STD_MAP) にあるものは ROS 2 の標準メッセージにし、文は作らない
//!   (標準メッセージの .msg は ROS 2 の側にある、ブローカーは同梱する)。
//! - [`Ros2ExportOptions::names`] に書いた juiz の型は、その ROS の型にし、文は作らない (対応表 §7.4)。
//! - 既定値は書かない (RIHS01 に入らず、値はブローカーが juiz の既定値で埋めてから書くため)。

use std::collections::HashMap;

use juiz_types::{DataType, EnumType, RecordField, RecordType, ATTR_MAX_ITEMS, ATTR_MAX_LENGTH, ATTR_MIN_ITEMS};
use serde_json::Value;

use super::{ATTR_ROS_TYPE, ROS2_NAMESPACE, STD_MAP};
use crate::constants::ATTR_CONSTANTS;
use crate::IdlError;

/// 書き出し方
#[derive(Clone, Debug)]
pub struct Ros2ExportOptions {
    /// juiz_std の型を ROS 2 の標準メッセージにする ([`STD_MAP`] を逆に引く)
    pub std_map: bool,
    /// juiz の型の完全名 → ROS の型 (`pkg/msg/Name`)。ここに書いた型は文を作らない (対応表、ros2-broker.md §7.4)
    pub names: HashMap<String, String>,
    /// 名前の規則 (§7.8) より先に使う、juiz の型の完全名 → ROS の型。文は作る (対応表で独自型の名前だけ変えるとき)
    pub renames: HashMap<String, String>,
}

impl Default for Ros2ExportOptions {
    fn default() -> Self {
        Self {
            std_map: true,
            names: HashMap::new(),
            renames: HashMap::new(),
        }
    }
}

/// 書き出した 1 つのメッセージ
#[derive(Clone, Debug, PartialEq)]
pub struct Ros2Message {
    /// ROS の型 (`acme_robot_msgs/msg/Foo`)
    pub ros_type: String,
    /// 元の juiz の型の完全名
    pub juiz_type: String,
    /// `.msg` の文
    pub text: String,
}

/// 書き出しの結果
#[derive(Clone, Debug, PartialEq)]
pub struct Ros2Export {
    /// 渡した型の ROS の型 (`pkg/msg/Name`)
    pub ros_type: String,
    /// 作った文。参照される型が先 (渡した型が最後)。標準メッセージと [`Ros2ExportOptions::names`] の型は入らない
    pub messages: Vec<Ros2Message>,
}

/// 名前の規則 (§7.8) で、juiz の型の完全名から ROS の型 (`pkg/msg/Name`) を作る。
/// 名前空間 `ros2.<pkg>.msg` は `<pkg>/msg/<Name>` に戻す。規則に合わなければエラー
pub fn ros_type_name(namespace: &str, name: &str) -> Result<String, String> {
    let full = if namespace.is_empty() {
        name.to_owned()
    } else {
        format!("{namespace}.{name}")
    };
    let parts: Vec<&str> = namespace.split('.').collect();
    let package = if parts.len() == 3 && parts[0] == ROS2_NAMESPACE && parts[2] == "msg" {
        parts[1].to_owned()
    } else if namespace.is_empty() {
        return Err(format!(
            "the type '{full}' has no namespace, so it has no ROS 2 package. Map it to a ROS 2 type in a type map"
        ));
    } else {
        format!("{}_msgs", namespace.replace('.', "_").to_ascii_lowercase())
    };
    if !is_package_name(&package) {
        return Err(format!(
            "the ROS 2 package name '{package}' made from the type '{full}' breaks the rules of ROS 2 \
             ([a-z][a-z0-9_]*, no '__'). Map the type to a ROS 2 type in a type map"
        ));
    }
    if !is_message_name(name) {
        return Err(format!(
            "the type name '{name}' of '{full}' is not a ROS 2 message name ([A-Z][A-Za-z0-9]*). \
             Map the type to a ROS 2 type in a type map"
        ));
    }
    Ok(format!("{package}/msg/{name}"))
}

/// ROS 2 のパッケージ名の規則
pub fn is_package_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !s.contains("__")
        && !s.ends_with('_')
}

/// ROS 2 のメッセージ名の規則
pub fn is_message_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase()) && s.chars().all(|c| c.is_ascii_alphanumeric())
}

/// ROS 2 のフィールド名の規則 (`[a-z][a-z0-9_]*`、`__` を含まない、`_` で終わらない)
pub fn is_field_name(s: &str) -> bool {
    is_package_name(s)
}

fn is_constant_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase())
        && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !s.contains("__")
        && !s.ends_with('_')
}

/// juiz の型 `t` (レコード) から ROS 2 の型の記述を作る
pub fn export_ros2(t: &DataType, options: &Ros2ExportOptions) -> Result<Ros2Export, IdlError> {
    let DataType::Record(r) = t else {
        return Err(generate_error(format!(
            "only a record can be a ROS 2 message ('{}' is not a record)",
            t.display_name()
        )));
    };
    let mut ex = Exporter {
        options,
        names: HashMap::new(),
        by_ros: HashMap::new(),
        messages: Vec::new(),
    };
    let ros_type = ex.record(r, &mut Vec::new())?;
    Ok(Ros2Export {
        ros_type,
        messages: ex.messages,
    })
}

fn generate_error(message: String) -> IdlError {
    IdlError::Generate { message }
}

/// juiz の完全名 → ROS の型 (STD_MAP の逆引き)
pub fn std_ros_type(juiz_full_name: &str) -> Option<String> {
    STD_MAP
        .iter()
        .find(|(_, _, _, full)| *full == juiz_full_name)
        .map(|(p, n, _, _)| format!("{p}/msg/{n}"))
}

struct Exporter<'a> {
    options: &'a Ros2ExportOptions,
    /// juiz の完全名 → ROS の型 (決めたもの)
    names: HashMap<String, String>,
    /// ROS の型 → juiz の完全名 (ぶつかりを見つける)
    by_ros: HashMap<String, String>,
    messages: Vec<Ros2Message>,
}

impl Exporter<'_> {
    /// レコードの ROS の型。まだ文を作っていなければ作る
    fn record(&mut self, r: &RecordType, visiting: &mut Vec<String>) -> Result<String, IdlError> {
        let full = r.full_name();
        if let Some(n) = self.names.get(&full) {
            return Ok(n.clone());
        }
        if let Some(n) = self.options.names.get(&full) {
            self.names.insert(full, n.clone());
            return Ok(n.clone());
        }
        if self.options.std_map {
            if let Some(n) = std_ros_type(&full) {
                self.names.insert(full, n.clone());
                return Ok(n);
            }
        }
        if visiting.contains(&full) {
            return Err(generate_error(format!(
                "the type '{full}' refers to itself, which a ROS 2 message can not"
            )));
        }
        let ros_type = match self.options.renames.get(&full) {
            Some(n) => n.clone(),
            None => ros_type_name(&r.namespace, &r.name).map_err(generate_error)?,
        };
        if let Some(other) = self.by_ros.get(&ros_type) {
            if other != &full {
                return Err(generate_error(format!(
                    "the types '{other}' and '{full}' are both '{ros_type}' in ROS 2. Map one of them in a type map"
                )));
            }
        }
        let package = ros_type.split('/').next().unwrap_or_default().to_owned();
        visiting.push(full.clone());
        let mut lines = vec![format!(
            "# {full}: made from the juiz type by juiz_idl::ros2::export_ros2 (docs/spec/ros2-broker.md 7.1)"
        )];
        if let Some(doc) = &r.doc {
            lines.extend(doc.lines().map(|l| format!("# {l}")));
        }
        lines.push(String::new());
        if let Some(Value::Array(constants)) = r.attributes.get(ATTR_CONSTANTS) {
            for c in constants {
                lines.push(constant_line(c, &full)?);
            }
        }
        for f in r.fields.iter() {
            let at = format!("{full}.{}", f.name);
            if !is_field_name(&f.name) {
                return Err(generate_error(format!(
                    "{at}: the field name is not a ROS 2 field name ([a-z][a-z0-9_]*, no '__', not ending with '_')"
                )));
            }
            if let Some(doc) = &f.doc {
                lines.extend(doc.lines().map(|l| format!("# {l}")));
            }
            let (ty, enum_type) = self.field_type(f, &package, &at, visiting)?;
            if let Some(e) = enum_type {
                for s in e.symbols.iter() {
                    let name = format!("{}_{}", f.name, s).to_ascii_uppercase();
                    if is_constant_name(&name) {
                        lines.push(format!("string {name}={}", serde_json::to_string(s).unwrap()));
                    }
                }
            }
            lines.push(format!("{ty} {}", f.name));
        }
        visiting.pop();
        let mut text = lines.join("\n");
        text.push('\n');
        self.names.insert(full.clone(), ros_type.clone());
        self.by_ros.insert(ros_type.clone(), full.clone());
        self.messages.push(Ros2Message {
            ros_type: ros_type.clone(),
            juiz_type: full,
            text,
        });
        Ok(ros_type)
    }

    /// フィールドの型の書き方 (`int32`、`string<=8`、`geometry_msgs/Point[]` など)
    fn field_type(
        &mut self,
        f: &RecordField,
        package: &str,
        at: &str,
        visiting: &mut Vec<String>,
    ) -> Result<(String, Option<EnumType>), IdlError> {
        let attr_u64 = |k: &str| f.attributes.get(k).and_then(Value::as_u64);
        let ros_type = f.attributes.get(ATTR_ROS_TYPE).and_then(Value::as_str);
        let suffix = |min: Option<u64>, max: Option<u64>| match (min, max) {
            (Some(a), Some(b)) if a == b => format!("[{a}]"),
            (_, Some(b)) => format!("[<={b}]"),
            _ => "[]".to_owned(),
        };
        let (element, array) = match &f.data_type {
            DataType::Bytes => {
                let base = match ros_type {
                    Some(p @ ("byte" | "uint8" | "char")) => p,
                    _ => "uint8",
                };
                return Ok((
                    format!("{base}{}", suffix(attr_u64(ATTR_MIN_ITEMS), attr_u64(ATTR_MAX_ITEMS))),
                    None,
                ));
            }
            DataType::Array(inner) => (
                inner.as_ref(),
                Some(suffix(attr_u64(ATTR_MIN_ITEMS), attr_u64(ATTR_MAX_ITEMS))),
            ),
            DataType::Optional { inner, .. } => (inner.as_ref(), Some("[<=1]".to_owned())),
            other => (other, None),
        };
        let (base, enum_type) = match element {
            DataType::Boolean => ("bool".to_owned(), None),
            DataType::Int => (
                match ros_type {
                    Some(p @ ("int8" | "uint8" | "int16" | "uint16" | "byte" | "char" | "int32")) => p,
                    _ => "int32",
                }
                .to_owned(),
                None,
            ),
            DataType::Long => (
                match ros_type {
                    Some(p @ ("uint32" | "uint64" | "int64")) => p,
                    _ => "int64",
                }
                .to_owned(),
                None,
            ),
            DataType::Float => ("float32".to_owned(), None),
            DataType::Double => ("float64".to_owned(), None),
            DataType::String => {
                let wide = ros_type == Some("wstring");
                let bound = attr_u64(ATTR_MAX_LENGTH).map(|n| format!("<={n}")).unwrap_or_default();
                (format!("{}{bound}", if wide { "wstring" } else { "string" }), None)
            }
            DataType::Enum(e) => ("string".to_owned(), Some(e.clone())),
            DataType::Record(r) => {
                let name = self.record(r, visiting)?;
                let mut parts = name.split('/');
                let (p, n) = (parts.next().unwrap_or_default(), parts.nth(1).unwrap_or_default());
                (if p == package { n.to_owned() } else { format!("{p}/{n}") }, None)
            }
            DataType::Bytes => {
                return Err(generate_error(format!(
                    "{at}: an array of bytes can not be a ROS 2 field"
                )))
            }
            DataType::Array(_) | DataType::Optional { .. } => {
                return Err(generate_error(format!(
                    "{at}: an array of arrays (or of optional values) can not be a ROS 2 field"
                )))
            }
            DataType::Union(_) => {
                return Err(generate_error(format!(
                    "{at}: a union of records ('{}') has no ROS 2 type (datatype.md §11.1)",
                    element.display_name()
                )))
            }
            other => {
                return Err(generate_error(format!(
                    "{at}: '{}' has no ROS 2 type (map and any can be sent only as the generic type, image only as a topic)",
                    other.display_name()
                )))
            }
        };
        Ok((format!("{base}{}", array.unwrap_or_default()), enum_type))
    }
}

fn constant_line(c: &Value, full: &str) -> Result<String, IdlError> {
    let bad = || generate_error(format!("{full}: a constant of {ATTR_CONSTANTS} can not be read ({c})"));
    let name = c.get("name").and_then(Value::as_str).ok_or_else(bad)?;
    let ty = c
        .get("ros_type")
        .and_then(Value::as_str)
        .or_else(|| match c.get("type").and_then(Value::as_str) {
            Some("boolean") => Some("bool"),
            Some("int") => Some("int32"),
            Some("long") => Some("int64"),
            Some("float") => Some("float32"),
            Some("double") => Some("float64"),
            Some("string") => Some("string"),
            _ => None,
        })
        .ok_or_else(bad)?;
    let value = c.get("value").ok_or_else(bad)?;
    let value = match value {
        Value::String(s) => serde_json::to_string(s).unwrap(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => return Err(bad()),
    };
    Ok(format!("{ty} {name}={value}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_types() {
        assert_eq!(ros_type_name("acme.robot", "Foo").unwrap(), "acme_robot_msgs/msg/Foo");
        assert_eq!(
            ros_type_name("juiz_std.geometry", "Pose2D").unwrap(),
            "juiz_std_geometry_msgs/msg/Pose2D"
        );
        assert_eq!(ros_type_name("ros2.demo_msgs.msg", "Sample").unwrap(), "demo_msgs/msg/Sample");
        assert_eq!(ros_type_name("Acme.Robot", "Foo").unwrap(), "acme_robot_msgs/msg/Foo");
        assert!(ros_type_name("", "Foo").is_err());
        assert!(ros_type_name("acme", "foo").is_err());
        assert!(ros_type_name("acme", "Foo_Bar").is_err());
        assert!(ros_type_name("_acme", "Foo").is_err());
        assert!(ros_type_name("acme__x", "Foo").is_err());
        assert_eq!(std_ros_type("juiz_std.geometry.Twist").as_deref(), Some("geometry_msgs/msg/Twist"));
        assert_eq!(std_ros_type("juiz_std.geometry.Pose2D"), None);
    }
}
