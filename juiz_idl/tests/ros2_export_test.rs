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

const ROBOT_JIDL: &str = r#"
namespace acme.robot;
import idl "juiz_std/geometry.jidl";
import idl "inner.jidl";

enum Mode { Idle, Run } = Idle;

record Wheel {
  double speed = 0.0;
}

record Status {
  string name = "";
  Mode mode = "Idle";
  array<Wheel> wheels = [];
  juiz_std.geometry.Twist cmd;
  ros2.demo_msgs.msg.Inner? extra = null;
}

record Bag {
  map<string> tags = {};
}
"#;

const INNER_JIDL: &str = r#"
namespace ros2.demo_msgs.msg;
record Inner {
  int x = 0;
}
"#;

fn robot_types(name: &str) -> Vec<DataType> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("inner.jidl"), INNER_JIDL).unwrap();
    std::fs::write(dir.join("robot.jidl"), ROBOT_JIDL).unwrap();
    juiz_idl::load_files(&[dir.join("robot.jidl")])
        .unwrap()
        .types
}

/// export-ros2 のパッケージ: 標準メッセージ・取り込んだ型は書かずに依存にし、ROS の型にできない型は飛ばす (#670)
#[test]
fn packages_of_all_records() {
    use juiz_idl::ros2::{export_ros2_packages, Ros2PackageOptions};
    let types = robot_types("ros2_export_packages_all");
    let p = export_ros2_packages(&types, &Ros2PackageOptions::default(), false).unwrap();
    let paths: Vec<String> = p
        .files
        .iter()
        .map(|f| f.path.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        paths,
        vec![
            "acme_robot_msgs/package.xml",
            "acme_robot_msgs/CMakeLists.txt",
            "acme_robot_msgs/msg/Status.msg",
            "acme_robot_msgs/msg/Wheel.msg",
        ]
    );
    // map を含む Bag は飛ばす
    assert!(
        p.warnings.iter().any(|w| w.contains("acme.robot.Bag")),
        "{:?}",
        p.warnings
    );
    assert_eq!(
        p.ros_types["acme.robot.Status"],
        "acme_robot_msgs/msg/Status"
    );
    let file = |name: &str| {
        &p.files
            .iter()
            .find(|f| f.path.to_string_lossy() == name)
            .unwrap()
            .contents
    };
    let xml = file("acme_robot_msgs/package.xml");
    assert!(xml.contains("<name>acme_robot_msgs</name>"), "{xml}");
    assert!(xml.contains("<depend>demo_msgs</depend>"), "{xml}");
    assert!(xml.contains("<depend>geometry_msgs</depend>"), "{xml}");
    assert!(
        xml.contains("<member_of_group>rosidl_interface_packages</member_of_group>"),
        "{xml}"
    );
    let cmake = file("acme_robot_msgs/CMakeLists.txt");
    assert!(
        cmake.contains(
            "\"msg/Status.msg\"\n  \"msg/Wheel.msg\"\n  DEPENDENCIES demo_msgs geometry_msgs\n"
        ),
        "{cmake}"
    );
    let status = file("acme_robot_msgs/msg/Status.msg");
    assert!(status.contains("\nWheel[] wheels\n"), "{status}");
    assert!(status.contains("\ngeometry_msgs/Twist cmd\n"), "{status}");
    assert!(
        status.contains("\ndemo_msgs/Inner[<=1] extra\n"),
        "{status}"
    );
    assert!(status.contains("string MODE_IDLE=\"Idle\""), "{status}");
    // 書いた文は export_ros2 の文と同じ (ブローカーと同じ型ハッシュになる)
    let t = types
        .iter()
        .find(|t| t.full_name().as_deref() == Some("acme.robot.Status"))
        .unwrap();
    let ex = export_ros2(t, &Ros2ExportOptions::default()).unwrap();
    let m = ex
        .messages
        .iter()
        .find(|m| m.ros_type == "acme_robot_msgs/msg/Status")
        .unwrap();
    assert_eq!(status, &m.text);
}

#[test]
fn packages_of_selected_types_and_options() {
    use juiz_idl::ros2::{export_ros2_packages, Ros2PackageOptions};
    let types = robot_types("ros2_export_packages_selected");
    let pick = |n: &str| {
        types
            .iter()
            .find(|t| t.full_name().as_deref() == Some(n))
            .unwrap()
            .clone()
    };
    // 選んだ型が ROS の型にできなければエラー
    assert!(export_ros2_packages(
        &[pick("acme.robot.Bag")],
        &Ros2PackageOptions::default(),
        true
    )
    .is_err());
    // 名前を変える・取り込んだ型も書く・標準メッセージにしない
    let mut o = Ros2PackageOptions::default();
    o.include_ros2 = true;
    o.export.std_map = false;
    o.export
        .renames
        .insert("acme.robot.Wheel".into(), "acme_msgs/msg/WheelState".into());
    o.maintainer = "Taro <taro@example.org>".into();
    let p = export_ros2_packages(&[pick("acme.robot.Status")], &o, true).unwrap();
    let paths: Vec<String> = p
        .files
        .iter()
        .map(|f| f.path.to_string_lossy().into_owned())
        .collect();
    for want in [
        "acme_msgs/msg/WheelState.msg",
        "acme_robot_msgs/msg/Status.msg",
        "demo_msgs/msg/Inner.msg",
        "juiz_std_geometry_msgs/msg/Twist.msg",
        "juiz_std_geometry_msgs/msg/Vector3.msg",
    ] {
        assert!(paths.iter().any(|p| p == want), "{want} in {paths:?}");
    }
    let xml = &p
        .files
        .iter()
        .find(|f| f.path.to_string_lossy() == "acme_robot_msgs/package.xml")
        .unwrap()
        .contents;
    assert!(xml.contains("<depend>acme_msgs</depend>"), "{xml}");
    assert!(
        xml.contains("<maintainer email=\"taro@example.org\">Taro</maintainer>"),
        "{xml}"
    );
    // 既にある ROS の型にする (文を書かない)
    let mut o = Ros2PackageOptions::default();
    o.export
        .names
        .insert("acme.robot.Wheel".into(), "acme_msgs/msg/WheelState".into());
    let p = export_ros2_packages(&[pick("acme.robot.Status")], &o, true).unwrap();
    assert!(!p
        .files
        .iter()
        .any(|f| f.path.to_string_lossy().contains("WheelState")));
}

/// juiz-idl export-ros2 の引数
#[test]
fn export_ros2_command() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ros2_export_command");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("inner.jidl"), INNER_JIDL).unwrap();
    std::fs::write(dir.join("robot.jidl"), ROBOT_JIDL).unwrap();
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: juiz_idl::cli::IdlArgs,
    }
    let out = dir.join("out");
    let cli = Cli::try_parse_from([
        "juiz-idl".as_ref(),
        "export-ros2".as_ref(),
        dir.join("robot.jidl").as_os_str(),
        "-t".as_ref(),
        "acme.robot.Wheel".as_ref(),
        "--rename".as_ref(),
        "acme.robot.Wheel=acme_msgs/WheelState".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
    ])
    .unwrap();
    juiz_idl::cli::run(&cli.args).unwrap();
    assert!(out.join("acme_msgs/msg/WheelState.msg").exists());
    assert!(out.join("acme_msgs/package.xml").exists());
    // .juizapp と --from-system は juiz idl だけ
    let cli = Cli::try_parse_from(["juiz-idl", "export-ros2", "--from-system"]).unwrap();
    assert!(juiz_idl::cli::run(&cli.args)
        .unwrap_err()
        .to_string()
        .contains("juiz idl export-ros2"));
    // 名前の書き方の誤り
    let cli = Cli::try_parse_from([
        "juiz-idl".as_ref(),
        "export-ros2".as_ref(),
        dir.join("robot.jidl").as_os_str(),
        "--rename".as_ref(),
        "acme.robot.Wheel=Wheel".as_ref(),
    ])
    .unwrap();
    assert!(juiz_idl::cli::run(&cli.args).is_err());
}

/// 取り込んだ型 (import_message) から書いた .jidl は、import-ros2 が .msg から書く .jidl と同じ
/// (`juiz idl import-ros2 --from-system`、ROS 2 ブローカー Step 6、issue #671、ros2-broker.md §7.7)
#[test]
fn import_ros2_types_writes_what_import_ros2_writes() {
    let t = import_message("demo_msgs/msg/Sample", &options()).unwrap();
    let from_types = juiz_idl::ros2::import_ros2_types(std::slice::from_ref(&t)).unwrap();
    let from_msg = import_ros2(&[fixtures().join("demo_msgs/msg/Sample.msg")], &options()).unwrap();
    let mut a: Vec<(PathBuf, String)> = from_types.files.iter().map(|f| (f.path.clone(), f.contents.clone())).collect();
    let mut b: Vec<(PathBuf, String)> = from_msg.files.iter().map(|f| (f.path.clone(), f.contents.clone())).collect();
    a.sort();
    b.sort();
    assert!(!a.is_empty());
    assert_eq!(a, b);
    // 書いた .jidl を読むと同じ指紋
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ros2_import_ros2_types");
    let _ = std::fs::remove_dir_all(&out);
    juiz_idl::write_files(&from_types.files, &out).unwrap();
    let written: Vec<PathBuf> = from_types.files.iter().map(|f| out.join(&f.path)).collect();
    let model = juiz_idl::load_files_with(&written, &Default::default()).unwrap();
    assert_eq!(model.get_type("ros2.demo_msgs.msg.Sample").unwrap().fingerprint(), t.fingerprint());
    // ROS 2 のメッセージの型でないレコードは書かない (警告)
    let other = load_str("namespace acme.robot;\nrecord Foo { int x = 0; }\n", "foo.jidl").unwrap();
    let r = juiz_idl::ros2::import_ros2_types(&[other.get_type("acme.robot.Foo").unwrap().clone()]).unwrap();
    assert!(r.files.is_empty());
    assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
}

/// `juiz-idl export-ros2 --services` は Process の宣言から .srv を書く (ROS 2 ブローカー Step 8、issue #673、ros2-broker.md §17.4)
#[test]
fn export_ros2_services_command() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ros2_export_services");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("calc.jidl"),
        "namespace acme.calc;\nrecord Point { double x; double y; }\nprocess long add_two(long a, long b = 1);\nprocess void go(Point goal);\n",
    )
    .unwrap();
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: juiz_idl::cli::IdlArgs,
    }
    let out = dir.join("out");
    let cli = Cli::try_parse_from([
        "juiz-idl".as_ref(),
        "export-ros2".as_ref(),
        dir.join("calc.jidl").as_os_str(),
        "--services".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
    ])
    .unwrap();
    juiz_idl::cli::run(&cli.args).unwrap();
    // jidl の Process の型の名前には名前空間が付かない (実行中の型の名前と同じ) ので juiz_srvs に入る
    let pkg = out.join("juiz_srvs");
    let srv = std::fs::read_to_string(pkg.join("srv/AddTwo.srv")).unwrap();
    let body: Vec<&str> = srv.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).collect();
    assert_eq!(body, ["int64 a", "int64 b", "---", "int64 result"]);
    let srv = std::fs::read_to_string(pkg.join("srv/Go.srv")).unwrap();
    assert!(srv.contains("acme_calc_msgs/Point goal"), "{srv}");
    assert!(out.join("acme_calc_msgs/msg/Point.msg").exists());
    let cmake = std::fs::read_to_string(pkg.join("CMakeLists.txt")).unwrap();
    assert!(cmake.contains("\"srv/AddTwo.srv\"") && cmake.contains("DEPENDENCIES acme_calc_msgs"), "{cmake}");
    let xml = std::fs::read_to_string(pkg.join("package.xml")).unwrap();
    assert!(xml.contains("<depend>acme_calc_msgs</depend>"), "{xml}");

    // --services が無ければ .srv は書かない
    let out2 = dir.join("out2");
    let cli = Cli::try_parse_from([
        "juiz-idl".as_ref(),
        "export-ros2".as_ref(),
        dir.join("calc.jidl").as_os_str(),
        "-o".as_ref(),
        out2.as_os_str(),
    ])
    .unwrap();
    juiz_idl::cli::run(&cli.args).unwrap();
    assert!(!out2.join("juiz_srvs").exists());
}
