//! juiz の Process の型 → ROS 2 のサービスの型 (`.srv` の文) (ros2-broker.md §17.4、ROS 2 ブローカー Step 8 #673)
//!
//! ROS 2 ブローカーが juiz の Process を ROS 2 の service として出すときと、`juiz idl export-ros2 --services` が
//! 同じものを使う。Request は引数を順に並べたもの、Response はフィールド `result` 1 つ (戻り値の型)。
//! フィールドの型は [`export_ros2`] と同じ規則 (§7.1) で、レコードの型はメッセージとして書く。
//!
//! 型の名前は Process の型の名前から作る ([`service_ros_type_name`])。

use juiz_types::{DataType, RecordField, RecordType};

use super::{export_ros2, is_field_name, is_message_name, is_package_name, Ros2ExportOptions, Ros2Message};
use crate::IdlError;

/// Response のフィールドの名前 (戻り値)
pub const RESULT_FIELD: &str = "result";
/// Process の型の名前に `.` が無いときのパッケージ
pub const DEFAULT_SRV_PACKAGE: &str = "juiz_srvs";
/// Request・Response の文を作るときの仮の名前空間 (書き出す文には残らない)
const TMP_NAMESPACE: &str = "juiz_srv_tmp";

/// 書き出す Process の型
#[derive(Clone, Debug)]
pub struct Ros2ServiceSpec {
    /// Process の型の名前 (`add`、`acme.robot.move_to`)
    pub type_name: String,
    /// 引数の名前と型 (並びのまま)
    pub arguments: Vec<(String, DataType)>,
    /// 戻り値の型。`null` なら Response は空
    pub output: DataType,
}

/// 書き出した 1 つのサービス
#[derive(Clone, Debug, PartialEq)]
pub struct Ros2ServiceExport {
    /// ROS の型 (`juiz_srvs/srv/Add`)
    pub ros_type: String,
    /// `.srv` の文
    pub text: String,
    /// 引数・戻り値の型が参照するメッセージ (参照される型が先)。標準メッセージと対応表の型は入らない
    pub messages: Vec<Ros2Message>,
}

/// `add_two`・`add-two`・`addTwo` → `AddTwo`
fn camel_case(s: &str) -> String {
    s.split(['_', '-'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// Process の型の名前から ROS 2 のサービスの型 (`<pkg>/srv/<Name>`) を作る (ros2-broker.md §17.4)。
/// `acme.robot.move_to` → `acme_robot_msgs/srv/MoveTo`、`add` → `juiz_srvs/srv/Add`。規則に合わなければエラー
pub fn service_ros_type_name(process_type_name: &str) -> Result<String, String> {
    let (namespace, last) = match process_type_name.rsplit_once('.') {
        Some((ns, last)) => (Some(ns), last),
        None => (None, process_type_name),
    };
    let package = match namespace {
        Some(ns) => format!("{}_msgs", ns.replace('.', "_").to_ascii_lowercase()),
        None => DEFAULT_SRV_PACKAGE.to_owned(),
    };
    let name = camel_case(last);
    if !is_package_name(&package) {
        return Err(format!(
            "the ROS 2 package name '{package}' made from the process type '{process_type_name}' breaks the rules of ROS 2 \
             ([a-z][a-z0-9_]*, no '__'). Give the service type with 'type' in the conf"
        ));
    }
    if !is_message_name(&name) {
        return Err(format!(
            "the service name '{name}' made from the process type '{process_type_name}' is not a ROS 2 type name \
             ([A-Z][A-Za-z0-9]*). Give the service type with 'type' in the conf"
        ));
    }
    Ok(format!("{package}/srv/{name}"))
}

/// Process の型 `spec` から ROS 2 のサービスの型の記述を作る
pub fn export_ros2_service(spec: &Ros2ServiceSpec, options: &Ros2ExportOptions) -> Result<Ros2ServiceExport, IdlError> {
    let ros_type = service_ros_type_name(&spec.type_name).map_err(|message| IdlError::Generate { message })?;
    let (package, name) = {
        let mut parts = ros_type.split('/');
        (parts.next().unwrap_or_default().to_owned(), parts.next_back().unwrap_or_default().to_owned())
    };
    let at = |f: &str| format!("process type '{}' ({ros_type}): {f}", spec.type_name);
    let mut request = RecordType::new(TMP_NAMESPACE, &format!("{name}_Request"));
    for (n, t) in spec.arguments.iter() {
        if !is_field_name(n) {
            return Err(IdlError::Generate {
                message: at(&format!(
                    "the argument name '{n}' is not a ROS 2 field name ([a-z][a-z0-9_]*, no '__', not ending with '_')"
                )),
            });
        }
        request = request.field(RecordField::new(n, t.clone()));
    }
    let mut response = RecordType::new(TMP_NAMESPACE, &format!("{name}_Response"));
    if spec.output != DataType::Null {
        response = response.field(RecordField::new(RESULT_FIELD, spec.output.clone()));
    }
    let mut messages: Vec<Ros2Message> = Vec::new();
    let mut part = |r: RecordType| -> Result<String, IdlError> {
        let full = r.full_name();
        let mut opts = options.clone();
        // 仮の型は、同じパッケージのメッセージとして文を作る (同じパッケージの型は名前だけで書かれる)
        opts.renames.insert(full.clone(), format!("{package}/msg/{}", r.name));
        let ex = export_ros2(&DataType::Record(r), &opts).map_err(|e| IdlError::Generate { message: at(&e.to_string()) })?;
        let mut body = String::new();
        for m in ex.messages {
            if m.juiz_type == full {
                // 頭の説明の行 (# …) と空行を除いたフィールドの並び
                body = m
                    .text
                    .lines()
                    .skip_while(|l| l.starts_with('#') || l.is_empty())
                    .map(|l| format!("{l}\n"))
                    .collect();
            } else if !messages.iter().any(|x| x.ros_type == m.ros_type) {
                messages.push(m);
            }
        }
        Ok(body)
    };
    let req = part(request)?;
    let res = part(response)?;
    let text = format!(
        "# {ros_type}: made from the juiz process type '{}' by juiz_idl::ros2::export_ros2_service (docs/spec/ros2-broker.md 17.4)\n\n{req}---\n{res}",
        spec.type_name
    );
    Ok(Ros2ServiceExport { ros_type, text, messages })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_services() {
        assert_eq!(service_ros_type_name("add").unwrap(), "juiz_srvs/srv/Add");
        assert_eq!(service_ros_type_name("add_two_ints").unwrap(), "juiz_srvs/srv/AddTwoInts");
        assert_eq!(service_ros_type_name("acme.robot.move_to").unwrap(), "acme_robot_msgs/srv/MoveTo");
        assert_eq!(service_ros_type_name("addTwo").unwrap(), "juiz_srvs/srv/AddTwo");
        assert!(service_ros_type_name("2add").is_err());
        assert!(service_ros_type_name("Acme.x").is_ok());
        assert!(service_ros_type_name("a__b.x").is_err());
    }

    #[test]
    fn service_text() {
        let point = DataType::Record(
            RecordType::new("acme.robot", "Point").field(RecordField::new("x", DataType::Double)),
        );
        let spec = Ros2ServiceSpec {
            type_name: "acme.robot.move_to".to_owned(),
            arguments: vec![
                ("goal".to_owned(), point.clone()),
                ("speed".to_owned(), DataType::Float),
                ("names".to_owned(), DataType::array(DataType::String)),
            ],
            output: DataType::Boolean,
        };
        let ex = export_ros2_service(&spec, &Ros2ExportOptions::default()).unwrap();
        assert_eq!(ex.ros_type, "acme_robot_msgs/srv/MoveTo");
        let body: Vec<&str> = ex.text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).collect();
        assert_eq!(body, ["Point goal", "float32 speed", "string[] names", "---", "bool result"]);
        assert_eq!(ex.messages.len(), 1);
        assert_eq!(ex.messages[0].ros_type, "acme_robot_msgs/msg/Point");

        // 別のパッケージの型は pkg/Name で書く。戻り値が無ければ Response は空
        let spec = Ros2ServiceSpec { type_name: "go".to_owned(), arguments: vec![("goal".to_owned(), point)], output: DataType::Null };
        let ex = export_ros2_service(&spec, &Ros2ExportOptions::default()).unwrap();
        let body: Vec<&str> = ex.text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).collect();
        assert_eq!(body, ["acme_robot_msgs/Point goal", "---"]);

        // 引数の名前が ROS の規則に合わなければエラー
        let spec = Ros2ServiceSpec { type_name: "go".to_owned(), arguments: vec![("Goal".to_owned(), DataType::Int)], output: DataType::Int };
        let e = export_ros2_service(&spec, &Ros2ExportOptions::default()).unwrap_err();
        assert!(e.to_string().contains("'Goal'"), "{e}");
    }
}

#[cfg(test)]
mod import_tests {
    use super::super::{import_service, Ros2ImportOptions};
    use juiz_types::DataType;

    #[test]
    fn services_are_imported() {
        let mut options = Ros2ImportOptions::default();
        options
            .texts
            .insert("example_interfaces/srv/AddTwoInts".to_owned(), "int64 a\nint64 b\n---\nint64 sum\n".to_owned());
        let t = import_service("example_interfaces/srv/AddTwoInts", &options).unwrap();
        let DataType::Record(req) = &t.request else { panic!("{:?}", t.request) };
        assert_eq!(req.full_name(), "ros2.example_interfaces.srv.AddTwoInts_Request");
        assert_eq!(req.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(req.fields[0].data_type, DataType::Long);
        let DataType::Record(res) = &t.response else { panic!("{:?}", t.response) };
        assert_eq!(res.full_name(), "ros2.example_interfaces.srv.AddTwoInts_Response");
        assert!(import_service("example_interfaces/srv/Nothing", &options).is_err());
        assert!(import_service("example_interfaces/msg/AddTwoInts", &options).is_err());
    }
}
