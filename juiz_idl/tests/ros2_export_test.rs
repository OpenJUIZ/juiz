//! juiz の型 → ROS 2 の型の記述 (`juiz_idl::ros2::export_ros2`) と、型の名前 1 つからの取り込み
//! (`juiz_idl::ros2::import_message`) のテスト (ROS 2 ブローカー Step 4、issue #669、ros2-broker.md §7)

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use juiz_idl::load_str;
use juiz_idl::ros2::{
    export_ros2, import_message, import_ros2, Ros2ExportOptions, Ros2ImportOptions,
};
use juiz_types::DataType;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ros2")
}

fn options() -> Ros2ImportOptions {
    Ros2ImportOptions {
        search_dirs: vec![fixtures()],
        ..Default::default()
    }
}

/// 名前 1 つで取り込んだ型は、import-ros2 で書き出した .jidl を読んだ型と同じ指紋
#[test]
fn import_message_has_the_fingerprint_of_import_ros2() {
    let t = import_message("demo_msgs/msg/Sample", &options()).unwrap();
    assert_eq!(t.full_name().unwrap(), "ros2.demo_msgs.msg.Sample");
    let imported = import_ros2(&[fixtures().join("demo_msgs/msg/Sample.msg")], &options()).unwrap();
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ros2_export_import_message");
    let _ = std::fs::remove_dir_all(&out);
    juiz_idl::write_files(&imported.files, &out).unwrap();
    let written: Vec<PathBuf> = imported.files.iter().map(|f| out.join(&f.path)).collect();
    let model = juiz_idl::load_files_with(&written, &Default::default()).unwrap();
    let loaded = model.get_type("ros2.demo_msgs.msg.Sample").unwrap();
    assert_eq!(t.fingerprint(), loaded.fingerprint());
    // pkg/Name でもよい
    let short = import_message("demo_msgs/Sample", &options()).unwrap();
    assert_eq!(short.fingerprint(), t.fingerprint());
}

#[test]
fn import_message_of_std_types_and_texts() {
    // 置き換わる標準メッセージは .msg が無くても juiz_std の型
    let twist = import_message("geometry_msgs/msg/Twist", &Ros2ImportOptions::default()).unwrap();
    assert_eq!(twist.full_name().unwrap(), "juiz_std.geometry.Twist");
    // std_map: false なら .msg が要る
    let e = import_message(
        "geometry_msgs/msg/Twist",
        &Ros2ImportOptions { std_map: false, ..Default::default() },
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("geometry_msgs/msg/Twist is not found"), "{e}");
    let mut o = Ros2ImportOptions::default();
    o.no_std_map.insert("geometry_msgs/msg/Twist".into());
    assert!(import_message("geometry_msgs/msg/Twist", &o).is_err());
    assert!(import_message("geometry_msgs/msg/Point", &o).is_ok());
    // 文で渡す (ファイルが先)
    let mut texts = HashMap::new();
    texts.insert("std_msgs/msg/String".to_owned(), "string data\n".to_owned());
    let s = import_message(
        "std_msgs/msg/String",
        &Ros2ImportOptions { texts, ..Default::default() },
    )
    .unwrap();
    assert_eq!(s.full_name().unwrap(), "ros2.std_msgs.msg.String");
    assert!(import_message("std_msgs/msg/Nothing", &options()).is_err());
    assert!(import_message("a/b/c/d", &options()).is_err());
}

/// ROS → juiz → ROS → juiz で同じ型に戻る (幅・長さ・定数を属性から書き戻す)
#[test]
fn round_trip_of_an_imported_message() {
    let t = import_message("demo_msgs/msg/Sample", &options()).unwrap();
    let ex = export_ros2(&t, &Ros2ExportOptions::default()).unwrap();
    assert_eq!(ex.ros_type, "demo_msgs/msg/Sample");
    let names: Vec<&str> = ex.messages.iter().map(|m| m.ros_type.as_str()).collect();
    // 参照される型が先。juiz_std に置き換わる標準メッセージは入らない
    assert_eq!(names, ["demo_msgs/msg/Inner", "demo_msgs/msg/Sample"]);
    let sample = &ex.messages[1].text;
    for line in [
        "uint8 MODE_A=1",
        "string NAME_PREFIX=\"demo_\"",
        "float64 SCALE=0.5",
        "std_msgs/Header header",
        "int16 small",
        "uint32 count",
        "uint64 big",
        "string<=10 label",
        "int32[3] fixed",
        "float64[<=4] bounded",
        "uint8[] blob",
        "uint8[2] pair",
        "geometry_msgs/Pose pose",
        "Inner[] inners",
        "wstring wide",
        "char letter",
    ] {
        assert!(sample.lines().any(|l| l == line), "no '{line}' in\n{sample}");
    }
    // 書き出した文を取り込み直すと同じ指紋
    let mut texts = HashMap::new();
    for m in ex.messages.iter() {
        texts.insert(m.ros_type.clone(), m.text.clone());
    }
    let again = import_message(
        "demo_msgs/msg/Sample",
        &Ros2ImportOptions { texts, ..Default::default() },
    )
    .unwrap();
    assert_eq!(again.fingerprint(), t.fingerprint());
}

const ACME: &str = r#"
namespace acme.robot;

enum Mode { IDLE, RUN };

record Wheel {
    double speed;
}

record Status {
    string name;
    int count;
    long total;
    float ratio;
    boolean ok;
    bytes blob;
    array<Wheel> wheels;
    double? limit;
    Mode mode;
    juiz_std.geometry.Twist twist;
}
"#;

fn acme_status() -> DataType {
    let src = format!("import idl \"juiz_std/geometry.jidl\";\n{ACME}");
    let src = src.replacen("import idl \"juiz_std/geometry.jidl\";\n\nnamespace acme.robot;", "namespace acme.robot;\nimport idl \"juiz_std/geometry.jidl\";", 1);
    let model = juiz_idl::load_files(&[write_tmp("acme_status.jidl", &src).as_path()]).unwrap();
    model.get_type("acme.robot.Status").unwrap().clone()
}

fn write_tmp(name: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ros2_export");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

#[test]
fn export_of_a_juiz_type() {
    let ex = export_ros2(&acme_status(), &Ros2ExportOptions::default()).unwrap();
    assert_eq!(ex.ros_type, "acme_robot_msgs/msg/Status");
    let names: Vec<&str> = ex.messages.iter().map(|m| m.ros_type.as_str()).collect();
    assert_eq!(names, ["acme_robot_msgs/msg/Wheel", "acme_robot_msgs/msg/Status"]);
    let text = &ex.messages[1].text;
    for line in [
        "string name",
        "int32 count",
        "int64 total",
        "float32 ratio",
        "bool ok",
        "uint8[] blob",
        "Wheel[] wheels",
        "float64[<=1] limit",
        "string MODE_IDLE=\"IDLE\"",
        "string MODE_RUN=\"RUN\"",
        "string mode",
        "geometry_msgs/Twist twist",
    ] {
        assert!(text.lines().any(|l| l == line), "no '{line}' in\n{text}");
    }
    // 対応表の型 (names) は文を作らず、その ROS の型にする。renames は名前だけ変える
    let mut o = Ros2ExportOptions::default();
    o.names.insert("acme.robot.Wheel".into(), "acme_msgs/msg/Wheel".into());
    o.renames.insert("acme.robot.Status".into(), "acme_msgs/msg/RobotStatus".into());
    let ex = export_ros2(&acme_status(), &o).unwrap();
    assert_eq!(ex.ros_type, "acme_msgs/msg/RobotStatus");
    assert_eq!(ex.messages.len(), 1);
    assert!(ex.messages[0].text.lines().any(|l| l == "Wheel[] wheels"), "{}", ex.messages[0].text);
    // std_map: false なら juiz_std の型も独自型の規則
    let o = Ros2ExportOptions { std_map: false, ..Default::default() };
    let ex = export_ros2(&acme_status(), &o).unwrap();
    assert!(ex.messages.iter().any(|m| m.ros_type == "juiz_std_geometry_msgs/msg/Twist"));
}

#[test]
fn export_errors() {
    let e = |src: &str, ty: &str| {
        let model = juiz_idl::load_files(&[write_tmp(&format!("{ty}.jidl"), src).as_path()]).unwrap();
        let t = model.get_type(&format!("acme.{ty}")).unwrap().clone();
        export_ros2(&t, &Ros2ExportOptions::default()).unwrap_err().to_string()
    };
    assert!(e("namespace acme;\nrecord M { map<int> m; }", "M").contains("has no ROS 2 type"));
    assert!(e("namespace acme;\nrecord A { any a; }", "A").contains("has no ROS 2 type"));
    assert!(e("namespace acme;\nrecord N { array<array<int>> n; }", "N").contains("array of arrays"));
    assert!(e("namespace acme;\nrecord C { int camelCase; }", "C").contains("not a ROS 2 field name"));
    assert!(e("namespace acme;\nrecord lower_case { int x; }", "lower_case").contains("not a ROS 2 message name"));
    assert!(export_ros2(&DataType::Double, &Ros2ExportOptions::default()).is_err());
    let _ = load_str;
}
