//! データ型 (issue #190、仕様 docs/spec/datatype.md §3〜§5、§7) のテスト

use juiz_types::*;
use serde_json::{json as jvalue, Value};

const POSE2D: &str = r#"{
  "type": "record", "name": "Pose2D", "namespace": "robot.geometry",
  "doc": "姿勢",
  "fields": [
    {"name": "position", "type": {"type": "record", "name": "Point2D", "fields": [
      {"name": "x", "type": "double"}, {"name": "y", "type": "double"}]}},
    {"name": "theta", "type": "double", "default": 0.0},
    {"name": "frame", "type": "string", "default": "map"},
    {"name": "comment", "type": ["null", "string"], "default": null, "aliases": ["note"]},
    {"name": "goal", "type": "Point2D"}
  ]
}"#;

fn schema(avro: &str) -> TypeSchema {
    TypeSchema::from_avro_str(avro).unwrap()
}

fn data_type(avro: &str) -> DataType {
    DataType::from_avro_str(avro).unwrap()
}

fn error_of<T: std::fmt::Debug>(r: Result<T>) -> TypeError {
    r.unwrap_err()
}

fn assert_schema_invalid(avro: &str) {
    match error_of(DataType::from_avro_str(avro)) {
        TypeError::SchemaInvalid { .. } => {}
        e => panic!("unexpected error {e:?} for {avro}"),
    }
}

// ---- §5 指紋 ----

/// PCF は Avro の仕様どおりでなければならない。
///
/// 期待値は Avro の Rust 実装 (apache-avro 0.19 の `Schema::canonical_form()`) で作ったもの。
/// apache-avro は serde_json の `arbitrary_precision` を有効にし、Value の形が変わって
/// プラグインと食い違うので、dev-dependencies には入れない。
#[test]
fn canonical_form_matches_apache_avro() {
    let cases = [
        (
            POSE2D,
            r#"{"name":"robot.geometry.Pose2D","type":"record","fields":[{"name":"position","type":{"name":"robot.geometry.Point2D","type":"record","fields":[{"name":"x","type":"double"},{"name":"y","type":"double"}]}},{"name":"theta","type":"double"},{"name":"frame","type":"string"},{"name":"comment","type":["null","string"]},{"name":"goal","type":"robot.geometry.Point2D"}]}"#,
        ),
        (r#""long""#, r#""long""#),
        (
            r#"{"type": "array", "items": {"type": "map", "values": ["null", "bytes"]}}"#,
            r#"{"type":"array","items":{"type":"map","values":["null","bytes"]}}"#,
        ),
        (
            r#"{"type": "enum", "name": "MotorMode", "namespace": "robot", "symbols": ["Idle", "Velocity"], "default": "Idle", "doc": "mode"}"#,
            r#"{"name":"robot.MotorMode","type":"enum","symbols":["Idle","Velocity"]}"#,
        ),
        (
            r#"{"type": "record", "name": "a.b.R", "fields": [
            {"name": "e", "type": ["long", "null"], "default": 3},
            {"name": "any1", "type": {"type": "record", "name": "Any", "namespace": "juiz", "fields": []}},
            {"name": "any2", "type": "juiz.Any"},
            {"name": "m", "type": {"type": "enum", "name": "M", "symbols": ["A"]}},
            {"name": "ms", "type": {"type": "array", "items": "M"}}
        ]}"#,
            r#"{"name":"a.b.R","type":"record","fields":[{"name":"e","type":["long","null"]},{"name":"any1","type":{"name":"juiz.Any","type":"record","fields":[]}},{"name":"any2","type":"juiz.Any"},{"name":"m","type":{"name":"a.b.M","type":"enum","symbols":["A"]}},{"name":"ms","type":{"type":"array","items":"a.b.M"}}]}"#,
        ),
    ];
    for (schema, expected) in cases.iter() {
        assert_eq!(
            data_type(schema).canonical_form(),
            *expected,
            "PCF differs for {schema}"
        );
    }
}

#[test]
fn fingerprint_is_sha256_of_canonical_form() {
    let t = data_type(r#""long""#);
    assert_eq!(t.canonical_form(), r#""long""#);
    // printf '%s' '"long"' | sha256sum
    assert_eq!(
        t.fingerprint(),
        "sha256:c32c497df6730c97fa07362aa5023f37d49a027ec452360778114cf427965add"
    );
    assert_eq!(fingerprint_of_canonical_form("\"long\""), t.fingerprint());
}

#[test]
fn fingerprint_ignores_doc_default_aliases() {
    let a = data_type(POSE2D);
    let b = data_type(
        &POSE2D
            .replace("\"default\": 0.0", "\"default\": 1.5")
            .replace("\"doc\": \"姿勢\",", "")
            .replace(", \"aliases\": [\"note\"]", ""),
    );
    assert_eq!(a.fingerprint(), b.fingerprint());
    // フィールドの順番や名前空間を変えると変わる
    let c = data_type(&POSE2D.replace("robot.geometry", "robot.geo"));
    assert_ne!(a.fingerprint(), c.fingerprint());
}

#[test]
fn optional_order_is_part_of_fingerprint() {
    let a = data_type(r#"["null", "long"]"#);
    let b = data_type(r#"["long", "null"]"#);
    assert_eq!(a.display_name(), "long?");
    assert_eq!(b.display_name(), "long?");
    assert_ne!(a.fingerprint(), b.fingerprint());
}

// ---- §3 データモデル ----

#[test]
fn display_names() {
    assert_eq!(data_type(POSE2D).display_name(), "robot.geometry.Pose2D");
    assert_eq!(
        data_type(r#"{"type": "array", "items": {"type": "map", "values": "long"}}"#)
            .display_name(),
        "array<map<long>>"
    );
    assert_eq!(
        data_type(r#"{"type": "record", "name": "Any", "namespace": "juiz", "fields": []}"#),
        DataType::Any
    );
    assert_eq!(
        data_type(r#"{"type": "record", "name": "juiz.Image", "fields": []}"#),
        DataType::Image
    );
}

#[test]
fn unsupported_schemas_are_errors() {
    assert_schema_invalid(r#"{"type": "fixed", "name": "F", "size": 4}"#);
    assert_schema_invalid(r#"["null", "long", "string"]"#);
    assert_schema_invalid(r#"["long", "string"]"#);
    assert_schema_invalid(r#"{"type": "long", "logicalType": "timestamp-millis"}"#);
    assert_schema_invalid(r#"{"type": "error", "name": "E", "fields": []}"#);
    // 予約名
    assert_schema_invalid(
        r#"{"type": "record", "name": "Foo", "namespace": "juiz", "fields": []}"#,
    );
    assert_schema_invalid(r#"{"type": "record", "name": "juiz.x.Foo", "fields": []}"#);
    assert_schema_invalid(
        r#"{"type": "record", "name": "Any", "namespace": "juiz", "fields": [{"name": "a", "type": "long"}]}"#,
    );
    // 再帰
    assert_schema_invalid(
        r#"{"type": "record", "name": "Node", "fields": [{"name": "next", "type": ["null", "Node"]}]}"#,
    );
    // image はレコードのフィールド・配列の要素・image? にできない
    let image = r#"{"type": "record", "name": "Image", "namespace": "juiz", "fields": []}"#;
    assert_schema_invalid(&format!(
        r#"{{"type": "record", "name": "R", "fields": [{{"name": "img", "type": {image}}}]}}"#
    ));
    assert_schema_invalid(&format!(r#"{{"type": "array", "items": {image}}}"#));
    assert_schema_invalid(&format!(r#"["null", {image}]"#));
    // 名前の規則・重複
    assert_schema_invalid(
        r#"{"type": "record", "name": "R", "fields": [{"name": "a-b", "type": "long"}]}"#,
    );
    assert_schema_invalid(
        r#"{"type": "record", "name": "R", "fields": [{"name": "a", "type": "long"}, {"name": "a", "type": "long"}]}"#,
    );
    assert_schema_invalid(r#"{"type": "enum", "name": "E", "symbols": ["A", "A"]}"#);
    assert_schema_invalid(r#"{"type": "enum", "name": "E", "symbols": ["A"], "default": "B"}"#);
    assert_schema_invalid(r#""Unknown""#);
    // 既定値が型に合わない、["null",T] の既定値は null だけ
    assert_schema_invalid(
        r#"{"type": "record", "name": "R", "fields": [{"name": "a", "type": "int", "default": "x"}]}"#,
    );
    assert_schema_invalid(
        r#"{"type": "record", "name": "R", "fields": [{"name": "a", "type": "int", "default": 3000000000}]}"#,
    );
    assert_schema_invalid(
        r#"{"type": "record", "name": "R", "fields": [{"name": "a", "type": ["null", "long"], "default": 1}]}"#,
    );
}

#[test]
fn to_avro_is_self_contained_and_keeps_doc_default_aliases() {
    let t = data_type(POSE2D);
    let avro = t.to_avro().unwrap();
    assert_eq!(DataType::from_avro(&avro).unwrap(), t);
    assert_eq!(avro["doc"], jvalue!("姿勢"));
    assert_eq!(avro["fields"][1]["default"], jvalue!(0.0));
    assert_eq!(avro["fields"][3]["aliases"], jvalue!(["note"]));
    // 2 回目の Point2D は完全名で参照する
    assert_eq!(avro["fields"][4]["type"], jvalue!("robot.geometry.Point2D"));
}

#[test]
fn nested_type_in_root_namespace_keeps_its_namespace() {
    let inner =
        DataType::Record(RecordType::new("", "Inner").field(RecordField::new("a", DataType::Long)));
    let outer =
        DataType::Record(RecordType::new("robot", "Outer").field(RecordField::new("inner", inner)));
    let avro = outer.to_avro().unwrap();
    let back = DataType::from_avro(&avro).unwrap();
    assert_eq!(back, outer);
    match &back {
        DataType::Record(r) => assert_eq!(r.fields[0].data_type.display_name(), "Inner"),
        _ => panic!(),
    }
}

#[test]
fn conflicting_named_types_are_errors() {
    let a =
        DataType::Record(RecordType::new("n", "P").field(RecordField::new("x", DataType::Long)));
    let b =
        DataType::Record(RecordType::new("n", "P").field(RecordField::new("x", DataType::Double)));
    let r = DataType::Record(
        RecordType::new("n", "R")
            .field(RecordField::new("a", a))
            .field(RecordField::new("b", b)),
    );
    match error_of(r.to_avro()) {
        TypeError::SchemaInvalid { .. } => {}
        e => panic!("{e:?}"),
    }
}

#[test]
fn type_schema_validate() {
    let s = schema(POSE2D);
    assert_eq!(s.name, "robot.geometry.Pose2D");
    s.validate().unwrap();
    assert!(s.identifier().starts_with("robot.geometry.Pose2D@sha256:"));
    assert_eq!(
        s.short_identifier(),
        format!("Pose2D@{}", &s.fingerprint[7..15])
    );
    let mut broken = s.clone();
    broken.fingerprint = "sha256:00".to_owned();
    assert!(broken.validate().is_err());
    let mut renamed = s.clone();
    renamed.name = "robot.geometry.Other".to_owned();
    assert!(renamed.validate().is_err());
    // JSON に出して読み戻せる
    let json = serde_json::to_value(&s).unwrap();
    let back: TypeSchema = serde_json::from_value(json).unwrap();
    assert_eq!(back, s);
}

#[test]
fn argument_type_names_from_schema() {
    let cases = [
        (r#""boolean""#, "Bool"),
        (r#""int""#, "Int"),
        (r#""long""#, "Int"),
        (r#""float""#, "Float"),
        (r#""double""#, "Float"),
        (r#""string""#, "String"),
        (r#""bytes""#, "String"),
        (
            r#"{"type": "enum", "name": "E", "symbols": ["A"]}"#,
            "String",
        ),
        (r#"{"type": "array", "items": "long"}"#, "Array"),
        (r#"{"type": "map", "values": "long"}"#, "Object"),
        (POSE2D, "Object"),
        (r#""juiz.Any""#, "Object"),
        (r#""juiz.Image""#, "Image"),
        (r#"["null", "double"]"#, "Float"),
    ];
    for (s, expected) in cases.iter() {
        assert_eq!(&data_type(s).argument_type_name(), expected, "{s}");
    }
}

// ---- §4 辞書での値 ----

fn check(avro: &str, v: Value) -> Result<()> {
    schema(avro).check_value(&v)
}

#[test]
fn value_check_primitives() {
    check(r#""int""#, jvalue!(1)).unwrap();
    assert!(check(r#""int""#, jvalue!(3000000000i64)).is_err());
    assert!(check(r#""int""#, jvalue!(1.0)).is_err());
    check(r#""long""#, jvalue!(3000000000i64)).unwrap();
    assert!(check(r#""long""#, jvalue!(u64::MAX)).is_err());
    check(r#""double""#, jvalue!(1)).unwrap();
    check(r#""float""#, jvalue!(1.5)).unwrap();
    assert!(check(r#""float""#, jvalue!(1e300)).is_err());
    check(r#""bytes""#, jvalue!("AAEC")).unwrap();
    assert!(check(r#""bytes""#, jvalue!("not base64!")).is_err());
    check(r#""juiz.Any""#, jvalue!({"anything": [1, "x"]})).unwrap();
    assert!(check(r#""juiz.Image""#, jvalue!({})).is_err());
    check(r#"["null", "long"]"#, jvalue!(null)).unwrap();
    check(r#"["null", "long"]"#, jvalue!(1)).unwrap();
    assert!(check(r#""long""#, jvalue!(null)).is_err());
}

#[test]
fn value_check_records() {
    let t = data_type(POSE2D);
    let full = read_value(
        &t,
        &jvalue!({"position": {"x": 1.0, "y": 2.0}, "goal": {"x": 0, "y": 0}, "comment": null, "extra": 1}),
        "Pose2D",
    )
    .unwrap();
    // 足りないフィールドは既定値で埋め、知らないキーは落とす
    assert_eq!(
        full,
        jvalue!({"position": {"x": 1.0, "y": 2.0}, "theta": 0.0, "frame": "map", "comment": null, "goal": {"x": 0, "y": 0}})
    );
    // 既定値のない T? のフィールドがなければエラー (この型は既定値 null があるので通る)
    match error_of(check(
        POSE2D,
        jvalue!({"position": {"x": 1.0}, "goal": {"x": 0, "y": 0}}),
    )) {
        TypeError::ValueDoesNotMatch {
            type_name, path, ..
        } => {
            assert_eq!(type_name, "robot.geometry.Point2D");
            assert_eq!(path, "Pose2D.position.y");
        }
        e => panic!("{e:?}"),
    }
    let no_default =
        r#"{"type": "record", "name": "R", "fields": [{"name": "c", "type": ["null", "string"]}]}"#;
    assert!(check(no_default, jvalue!({})).is_err());
    check(no_default, jvalue!({"c": null})).unwrap();
}

#[test]
fn value_check_enum_and_bytes_default() {
    let e = r#"{"type": "enum", "name": "E", "symbols": ["A", "B"]}"#;
    check(e, jvalue!("A")).unwrap();
    assert!(check(e, jvalue!("C")).is_err());
    let with_default =
        data_type(r#"{"type": "enum", "name": "E", "symbols": ["A", "B"], "default": "A"}"#);
    assert_eq!(
        read_value(&with_default, &jvalue!("C"), "E").unwrap(),
        jvalue!("A")
    );
    // bytes の既定値は Avro では 0〜255 の文字列、辞書では base64
    let r = data_type(
        r#"{"type": "record", "name": "R", "fields": [{"name": "b", "type": "bytes", "default": "\u0000\u0001ÿ"}]}"#,
    );
    assert_eq!(
        read_value(&r, &jvalue!({}), "R").unwrap(),
        jvalue!({"b": "AAH/"})
    );
}

#[test]
fn record_field_default_value_uses_dict_form() {
    let f = RecordField::new("b", DataType::Bytes)
        .default_value(jvalue!("AAH/"))
        .unwrap();
    assert_eq!(f.default, Some(jvalue!("\u{0}\u{1}\u{ff}")));
    assert_eq!(f.default_as_dict(), Some(jvalue!("AAH/")));
    // T? の並びは既定値で決まる (仕様 §9.2)
    let some = RecordField::new("o", DataType::optional(DataType::Long))
        .default_value(jvalue!(3))
        .unwrap();
    assert_eq!(
        some.data_type,
        DataType::Optional {
            inner: Box::new(DataType::Long),
            null_first: false
        }
    );
    let none = RecordField::new("o", DataType::optional(DataType::Long))
        .default_value(jvalue!(null))
        .unwrap();
    assert_eq!(none.data_type, DataType::optional(DataType::Long));
    assert!(RecordField::new("i", DataType::Int)
        .default_value(jvalue!("x"))
        .is_err());
}

// ---- §7 互換性 ----

fn compat(w: &str, r: &str) -> Compatibility {
    compare_types(Some(&schema(w)), Some(&schema(r))).unwrap()
}

fn record(fields: &str) -> String {
    format!(r#"{{"type": "record", "name": "R", "namespace": "n", "fields": [{fields}]}}"#)
}

#[test]
fn compatibility_results() {
    assert_eq!(compat(POSE2D, POSE2D), Compatibility::Same);
    assert_eq!(
        compare_types(None, Some(&schema(POSE2D))).unwrap(),
        Compatibility::Untyped
    );
    assert_eq!(
        compare_types(Some(&schema(POSE2D)), None).unwrap(),
        Compatibility::Untyped
    );
    // 既定値だけ違う → 指紋が同じなので「同じ」
    assert_eq!(
        compat(
            POSE2D,
            &POSE2D.replace("\"default\": 0.0", "\"default\": 2.0")
        ),
        Compatibility::Same
    );
}

#[test]
fn compatibility_primitives() {
    assert_eq!(compat(r#""int""#, r#""long""#), Compatibility::Compatible);
    assert_eq!(compat(r#""int""#, r#""double""#), Compatibility::Compatible);
    assert_eq!(compat(r#""long""#, r#""float""#), Compatibility::Compatible);
    assert_eq!(
        compat(r#""float""#, r#""double""#),
        Compatibility::Compatible
    );
    assert!(!compat(r#""long""#, r#""int""#).is_connectable());
    assert!(!compat(r#""double""#, r#""float""#).is_connectable());
    assert!(!compat(r#""string""#, r#""bytes""#).is_connectable());
    assert!(!compat(r#""bytes""#, r#""string""#).is_connectable());
    assert!(!compat(r#""boolean""#, r#""long""#).is_connectable());
}

#[test]
fn compatibility_any_image_optional_collections() {
    assert_eq!(compat(POSE2D, r#""juiz.Any""#), Compatibility::Compatible);
    assert_eq!(
        compat(r#""juiz.Any""#, r#""long""#),
        Compatibility::Compatible
    );
    assert_eq!(
        compat(r#""juiz.Image""#, r#""juiz.Any""#),
        Compatibility::Compatible
    );
    assert!(!compat(r#""juiz.Any""#, r#""juiz.Image""#).is_connectable());
    assert!(!compat(r#""juiz.Image""#, r#""bytes""#).is_connectable());
    assert_eq!(
        compat(r#""juiz.Image""#, r#""juiz.Image""#),
        Compatibility::Same
    );

    assert_eq!(
        compat(r#""long""#, r#"["null", "long"]"#),
        Compatibility::Compatible
    );
    assert_eq!(
        compat(r#"["null", "int"]"#, r#"["long", "null"]"#),
        Compatibility::Compatible
    );
    assert_eq!(
        compat(r#""null""#, r#"["null", "long"]"#),
        Compatibility::Compatible
    );
    assert!(!compat(r#"["null", "long"]"#, r#""long""#).is_connectable());

    assert_eq!(
        compat(
            r#"{"type": "array", "items": "int"}"#,
            r#"{"type": "array", "items": "long"}"#
        ),
        Compatibility::Compatible
    );
    assert!(!compat(
        r#"{"type": "map", "values": "long"}"#,
        r#"{"type": "map", "values": "int"}"#
    )
    .is_connectable());
    assert!(!compat(
        r#"{"type": "map", "values": "long"}"#,
        r#"{"type": "array", "items": "long"}"#
    )
    .is_connectable());
}

/// 仕様 §7.3 の表
#[test]
fn compatibility_evolution_table() {
    let old = record(r#"{"name": "a", "type": "long"}"#);
    let with_default =
        record(r#"{"name": "a", "type": "long"}, {"name": "b", "type": "long", "default": 0}"#);
    let without_default = record(r#"{"name": "a", "type": "long"}, {"name": "b", "type": "long"}"#);
    // 既定値つきのフィールドを足す: 新→旧 ○、旧→新 ○
    assert!(compat(&with_default, &old).is_connectable());
    assert!(compat(&old, &with_default).is_connectable());
    // 既定値なしのフィールドを足す: 新→旧 ○、旧→新 ×
    assert!(compat(&without_default, &old).is_connectable());
    match compat(&old, &without_default) {
        Compatibility::Incompatible { path, .. } => assert_eq!(path, "R.b"),
        c => panic!("{c:?}"),
    }
    // 名前を変えて aliases に古い名前
    let renamed = record(r#"{"name": "c", "type": "long", "aliases": ["a"]}"#);
    assert!(compat(&old, &renamed).is_connectable());
    let old_with_default = record(r#"{"name": "a", "type": "long", "default": 0}"#);
    assert!(compat(&renamed, &old_with_default).is_connectable());
    assert!(!compat(&renamed, &old).is_connectable());
    // int → long
    let int_field = record(r#"{"name": "a", "type": "int"}"#);
    assert!(compat(&int_field, &old).is_connectable());
    match compat(&old, &int_field) {
        Compatibility::Incompatible { path, .. } => assert_eq!(path, "R.a"),
        c => panic!("{c:?}"),
    }
    // 順番を変える
    let two = record(r#"{"name": "a", "type": "long"}, {"name": "b", "type": "long"}"#);
    let swapped = record(r#"{"name": "b", "type": "long"}, {"name": "a", "type": "long"}"#);
    assert_eq!(compat(&two, &swapped), Compatibility::Compatible);
    // 名前空間・名前を変える: aliases があれば ○
    let moved = r#"{"type": "record", "name": "R2", "namespace": "m", "aliases": ["n.R"], "fields": [{"name": "a", "type": "long"}]}"#;
    assert!(!compat(moved, &old).is_connectable());
    assert!(compat(&old, moved).is_connectable());
    // 中身が同じでも名前が違えば互換でない
    let other_name = r#"{"type": "record", "name": "S", "namespace": "n", "fields": [{"name": "a", "type": "long"}]}"#;
    assert!(!compat(&old, other_name).is_connectable());
}

#[test]
fn compatibility_enum() {
    let ab = r#"{"type": "enum", "name": "E", "symbols": ["A", "B"]}"#;
    let abc = r#"{"type": "enum", "name": "E", "symbols": ["A", "B", "C"]}"#;
    let ab_default = r#"{"type": "enum", "name": "E", "symbols": ["A", "B"], "default": "A"}"#;
    assert!(compat(ab, abc).is_connectable());
    assert!(!compat(abc, ab).is_connectable());
    assert!(compat(abc, ab_default).is_connectable());
}

#[test]
fn ensure_compatible_error() {
    let w = schema(r#""long""#);
    let r = schema(r#""int""#);
    match error_of(ensure_compatible(Some(&w), Some(&r))) {
        TypeError::Incompatible {
            writer,
            reader,
            path,
            ..
        } => {
            assert_eq!(writer, w.identifier());
            assert_eq!(reader, r.identifier());
            assert_eq!(path, "int");
        }
        e => panic!("{e:?}"),
    }
    ensure_compatible(None, Some(&r)).unwrap();
    ensure_compatible(Some(&r), Some(&w)).unwrap();
}

// ---- §4 非有限の浮動小数点数 (#683) ----

#[test]
fn value_check_non_finite_floats() {
    for t in [r#""float""#, r#""double""#] {
        check(t, jvalue!("NaN")).unwrap();
        check(t, jvalue!("Infinity")).unwrap();
        check(t, jvalue!("-Infinity")).unwrap();
        for bad in ["nan", "inf", "-inf", "+Infinity", "Inf", "1.0", ""] {
            assert!(check(t, jvalue!(bad)).is_err(), "{t} {bad}");
        }
    }
    // 配列・省略可能・レコードの中でも同じ
    check(
        r#"{"type": "array", "items": "float"}"#,
        jvalue!([1.0, "Infinity", "-Infinity", "NaN"]),
    )
    .unwrap();
    check(r#"["null", "double"]"#, jvalue!("NaN")).unwrap();
    // 型の外 (string・any) の文字列は数にしない
    check(r#""string""#, jvalue!("NaN")).unwrap();
    assert!(check(r#""long""#, jvalue!("Infinity")).is_err());
    // read_value は表し方を変えない
    let t = data_type(r#""double""#);
    assert_eq!(
        read_value(&t, &jvalue!("NaN"), "v").unwrap(),
        jvalue!("NaN")
    );
}

#[test]
fn float_value_conversions() {
    assert_eq!(float_to_value(1.5), jvalue!(1.5));
    assert_eq!(float_to_value(f64::NAN), jvalue!("NaN"));
    assert_eq!(float_to_value(f64::INFINITY), jvalue!("Infinity"));
    assert_eq!(float_to_value(f64::NEG_INFINITY), jvalue!("-Infinity"));
    assert_eq!(float_of_value(&jvalue!(2)), Some(2.0));
    assert!(float_of_value(&jvalue!("NaN")).unwrap().is_nan());
    assert_eq!(float_of_value(&jvalue!("Infinity")), Some(f64::INFINITY));
    assert_eq!(
        float_of_value(&jvalue!("-Infinity")),
        Some(f64::NEG_INFINITY)
    );
    assert_eq!(float_of_value(&jvalue!("inf")), None);
    assert_eq!(float_of_value(&jvalue!(null)), None);
}

#[test]
fn non_finite_floats_in_constraints_and_defaults() {
    // 範囲の制約は数として比べる。NaN はどの比較も偽なので制約に掛からない
    let r = DataType::Record(RecordType::new("n", "Range").field({
        let mut f = RecordField::new("r", DataType::Float);
        f.attributes.insert(ATTR_MINIMUM.to_owned(), jvalue!(0.0));
        f
    }));
    check_value(&r, &jvalue!({"r": "Infinity"})).unwrap();
    check_value(&r, &jvalue!({"r": "NaN"})).unwrap();
    assert!(check_value(&r, &jvalue!({"r": "-Infinity"})).is_err());
    // 既定値にも書ける
    let f = RecordField::new("range_max", DataType::Double)
        .default_value(jvalue!("Infinity"))
        .unwrap();
    assert_eq!(f.default_as_dict(), Some(jvalue!("Infinity")));
    let rec = DataType::Record(RecordType::new("n", "D").field(f));
    assert_eq!(
        read_value(&rec, &jvalue!({}), "v").unwrap(),
        jvalue!({"range_max": "Infinity"})
    );
    assert!(RecordField::new("x", DataType::Double)
        .default_value(jvalue!("inf"))
        .is_err());
}

// ---- §3.5 レコードの union (条件付きデータフロー Step 5.1、#700) ----

const RELOCALIZE: &str = r#"{"type": "record", "name": "Relocalize", "namespace": "robot.nav",
  "fields": [{"name": "hint", "type": "double", "default": 0.0}]}"#;
const HOLD: &str = r#"{"type": "record", "name": "Hold", "namespace": "robot.nav", "aliases": ["Wait"],
  "fields": [{"name": "reason", "type": "string"}]}"#;

fn action(with_null: bool) -> String {
    if with_null {
        format!(r#"["null", {RELOCALIZE}, {HOLD}]"#)
    } else {
        format!(r#"[{RELOCALIZE}, {HOLD}]"#)
    }
}

#[test]
fn record_union_reads_and_writes_avro() {
    let t = data_type(&action(true));
    let DataType::Union(branches) = &t else {
        panic!("not a union: {t:?}")
    };
    assert_eq!(branches.len(), 3);
    assert_eq!(branches[0], DataType::Null);
    assert_eq!(
        t.display_name(),
        "union { null, robot.nav.Relocalize, robot.nav.Hold }"
    );
    assert_eq!(t.argument_type_name(), "Object");
    assert!(t.is_nullable() && t.is_optional_union());
    assert_eq!(
        t.canonical_form(),
        r#"["null",{"name":"robot.nav.Relocalize","type":"record","fields":[{"name":"hint","type":"double"}]},{"name":"robot.nav.Hold","type":"record","fields":[{"name":"reason","type":"string"}]}]"#
    );
    // 書いて読み直すと同じ型 (doc・default・aliases も残る)
    let avro = t.to_avro().unwrap();
    assert_eq!(DataType::from_avro(&avro).unwrap(), t);
    let s = TypeSchema::from_data_type(&t).unwrap();
    assert_eq!(s.validate().unwrap(), t);
    // 並びは指紋に入る
    let swapped = data_type(&format!(r#"[{HOLD}, {RELOCALIZE}, "null"]"#));
    assert_ne!(swapped.fingerprint(), t.fingerprint());
    // null を除く
    let without = t.union_without_null();
    assert!(!without.is_optional_union());
    assert_eq!(without.union_records().unwrap().len(), 2);
    assert_eq!(DataType::optional(without.clone()), t);
    assert_eq!(
        t.union_branch("robot.nav.Hold").unwrap().full_name(),
        "robot.nav.Hold"
    );
}

#[test]
fn record_union_constructor_checks_branches() {
    let r = data_type(RELOCALIZE);
    let h = data_type(HOLD);
    assert!(DataType::record_union(vec![r.clone(), h.clone()]).is_ok());
    assert!(DataType::record_union(vec![DataType::Null, r.clone(), h.clone()]).is_ok());
    for bad in [
        vec![r.clone()],
        vec![DataType::Null, r.clone()],
        vec![r.clone(), r.clone()],
        vec![DataType::Null, DataType::Null, r.clone(), h.clone()],
        vec![r.clone(), DataType::Long],
        vec![r.clone(), DataType::Any],
        vec![r.clone(), DataType::optional(h.clone())],
    ] {
        assert!(
            matches!(
                DataType::record_union(bad.clone()),
                Err(TypeError::SchemaInvalid { .. })
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn record_union_unsupported_schemas() {
    assert_schema_invalid(&format!("[{RELOCALIZE}]"));
    assert_schema_invalid(r#"["null"]"#);
    assert_schema_invalid(r#"[]"#);
    assert_schema_invalid(&format!(r#"["null", "null", {RELOCALIZE}, {HOLD}]"#));
    assert_schema_invalid(&format!(r#"[{RELOCALIZE}, "long"]"#));
    assert_schema_invalid(&format!(r#"[{RELOCALIZE}, {HOLD}, ["null", "long"]]"#));
    assert_schema_invalid(&format!(
        r#"[{RELOCALIZE}, {{"type": "enum", "name": "E", "symbols": ["A"]}}]"#
    ));
    // 同じ完全名を 2 回
    assert_schema_invalid(&format!(r#"[{RELOCALIZE}, "robot.nav.Relocalize"]"#));
}

#[test]
fn record_union_values_are_wrapped_by_full_name() {
    let t = data_type(&action(true));
    let ok = jvalue!({"robot.nav.Hold": {"reason": "busy"}});
    assert_eq!(read_value(&t, &ok, "a").unwrap(), ok);
    // 足りないフィールドは既定値で埋める
    assert_eq!(
        read_value(&t, &jvalue!({"robot.nav.Relocalize": {}}), "a").unwrap(),
        jvalue!({"robot.nav.Relocalize": {"hint": 0.0}})
    );
    // 別名の鍵も読めて、読んだ値の鍵は完全名になる
    assert_eq!(
        read_value(&t, &jvalue!({"robot.nav.Wait": {"reason": "x"}}), "a").unwrap(),
        jvalue!({"robot.nav.Hold": {"reason": "x"}})
    );
    assert_eq!(read_value(&t, &Value::Null, "a").unwrap(), Value::Null);
    let without = t.union_without_null();
    for bad in [
        // null の枝が無い
        (without.clone(), Value::Null),
        // 包んでいない
        (t.clone(), jvalue!({"reason": "busy"})),
        // 鍵が 2 つ
        (
            t.clone(),
            jvalue!({"robot.nav.Hold": {"reason": "a"}, "robot.nav.Relocalize": {}}),
        ),
        // 短い名前は鍵にならない
        (t.clone(), jvalue!({"Hold": {"reason": "busy"}})),
        // 中身が合わない
        (t.clone(), jvalue!({"robot.nav.Hold": {}})),
        (t.clone(), jvalue!("robot.nav.Hold")),
    ] {
        assert!(
            matches!(
                read_value(&bad.0, &bad.1, "a"),
                Err(TypeError::ValueDoesNotMatch { .. })
            ),
            "{}",
            bad.1
        );
    }
}

#[test]
fn record_union_defaults_are_of_the_first_branch() {
    // Avro の既定値は最初の枝の値で、包まない。辞書の表記では完全名で包む
    let avro = format!(
        r#"{{"type": "record", "name": "Plan", "namespace": "robot.nav", "fields": [
          {{"name": "next", "type": [{RELOCALIZE}, {HOLD}], "default": {{"hint": 1.5}}}},
          {{"name": "maybe", "type": ["null", "Relocalize", "Hold"], "default": null}}]}}"#
    );
    let t = data_type(&avro);
    let DataType::Record(r) = &t else { panic!() };
    assert_eq!(
        r.fields[0].default_as_dict(),
        Some(jvalue!({"robot.nav.Relocalize": {"hint": 1.5}}))
    );
    assert_eq!(r.fields[1].default_as_dict(), Some(Value::Null));
    assert_eq!(
        read_value(&t, &jvalue!({}), "Plan").unwrap(),
        jvalue!({"next": {"robot.nav.Relocalize": {"hint": 1.5}}, "maybe": null})
    );
    // 最初の枝でない既定値はエラー
    assert_schema_invalid(&format!(
        r#"{{"type": "record", "name": "Plan", "fields": [
          {{"name": "next", "type": [{RELOCALIZE}, {HOLD}], "default": null}}]}}"#
    ));
    assert_schema_invalid(&format!(
        r#"{{"type": "record", "name": "Plan", "fields": [
          {{"name": "next", "type": ["null", {RELOCALIZE}, {HOLD}], "default": {{"hint": 1.0}}}}]}}"#
    ));
    // 辞書の表記で付ける
    let union = data_type(&action(false));
    let f = RecordField::new("next", union.clone())
        .default_value(jvalue!({"robot.nav.Relocalize": {"hint": 2.0}}))
        .unwrap();
    assert_eq!(f.default, Some(jvalue!({"hint": 2.0})));
    assert_eq!(
        f.default_as_dict(),
        Some(jvalue!({"robot.nav.Relocalize": {"hint": 2.0}}))
    );
    assert!(RecordField::new("next", union.clone())
        .default_value(jvalue!({"robot.nav.Hold": {"reason": "x"}}))
        .is_err());
    // 並べ替えない (指紋が変わるため)
    let optional = data_type(&action(true));
    let f = RecordField::new("maybe", optional.clone())
        .default_value(Value::Null)
        .unwrap();
    assert_eq!(f.data_type, optional);
}

#[test]
fn compatibility_record_unions() {
    let wr = format!(r#"[{RELOCALIZE}, {HOLD}]"#);
    let wide = format!(
        r#"["null", {RELOCALIZE}, {HOLD}, {{"type": "record", "name": "Stop", "namespace": "robot.nav", "fields": []}}]"#
    );
    // 枝が R にすべてあれば互換 (並びは問わない)
    assert_eq!(compat(&wr, &wide), Compatibility::Compatible);
    let swapped = format!(r#"[{HOLD}, {RELOCALIZE}]"#);
    assert_eq!(compat(&wr, &swapped), Compatibility::Compatible);
    // R に無い枝があれば互換でない
    assert!(!compat(&wide, &wr).is_connectable());
    // null の枝は R が null を含むときだけ
    assert!(!compat(&action(true), &wr).is_connectable());
    assert_eq!(compat(&action(true), &wide), Compatibility::Compatible);
    assert_eq!(compat(r#""null""#, &wide), Compatibility::Compatible);
    assert!(!compat(r#""null""#, &wr).is_connectable());
    // 別名で読める
    let renamed = r#"[{"type": "record", "name": "Relocalize", "namespace": "robot.nav",
        "fields": [{"name": "hint", "type": "double", "default": 0.0}]},
        {"type": "record", "name": "Pause", "namespace": "robot.nav", "aliases": ["Hold"],
        "fields": [{"name": "reason", "type": "string"}]}]"#;
    assert_eq!(compat(&wr, renamed), Compatibility::Compatible);
    // 枝の中身が合わなければ、位置は枝の完全名
    let bad_hold = r#"[{"type": "record", "name": "Relocalize", "namespace": "robot.nav",
        "fields": [{"name": "hint", "type": "double", "default": 0.0}]},
        {"type": "record", "name": "Hold", "namespace": "robot.nav",
        "fields": [{"name": "reason", "type": "long"}]}]"#;
    match compat(&wr, bad_hold) {
        Compatibility::Incompatible { path, .. } => {
            assert!(path.contains("robot.nav.Hold.reason"), "{path}")
        }
        c => panic!("{c:?}"),
    }
    // レコード・T? と union は混ぜない (辞書の包みが違う)
    assert!(!compat(RELOCALIZE, &wr).is_connectable());
    assert!(!compat(&wr, RELOCALIZE).is_connectable());
    assert!(!compat(&format!(r#"["null", {RELOCALIZE}]"#), &wide).is_connectable());
    assert!(!compat(&action(true), &format!(r#"["null", {RELOCALIZE}]"#)).is_connectable());
    // any は何でも読める
    assert_eq!(
        compat(&wr, r#"{"type": "record", "name": "Any", "namespace": "juiz", "fields": []}"#),
        Compatibility::Compatible
    );
}
