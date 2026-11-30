//! juiz-idl のパーサ・名前の解決・書き出しのテスト (issue #191)

use juiz_idl::{generate, load_files, load_str, IdlError, OutputKind};
use juiz_types::{DataType, RecordField, RecordType, TypeSchema};
use serde_json::{json, Value};

fn load(src: &str) -> juiz_idl::IdlModel {
    load_str(src, "test.jidl").unwrap()
}

fn load_err(src: &str) -> String {
    load_str(src, "test.jidl").unwrap_err().to_string()
}

#[test]
fn fingerprint_matches_juiz_types_builder() {
    let model = load(
        r#"
        namespace robot.geometry;
        /** 平面上の点 */
        record Point2D { double x; double y; }
        record Pose2D {
          Point2D position;
          double theta = 0.0;
          string frame = "map";
          @aliases(["note"]) string? comment = null;
        }
        "#,
    );
    let point = DataType::Record(
        RecordType::new("robot.geometry", "Point2D")
            .doc("平面上の点")
            .field(RecordField::new("x", DataType::Double))
            .field(RecordField::new("y", DataType::Double)),
    );
    let pose = DataType::Record(
        RecordType::new("robot.geometry", "Pose2D")
            .field(RecordField::new("position", point))
            .field(
                RecordField::new("theta", DataType::Double)
                    .default_value(json!(0.0))
                    .unwrap(),
            )
            .field(
                RecordField::new("frame", DataType::String)
                    .default_value(json!("map"))
                    .unwrap(),
            )
            .field(
                RecordField::new("comment", DataType::optional(DataType::String))
                    .alias("note")
                    .default_value(Value::Null)
                    .unwrap(),
            ),
    );
    assert_eq!(model.get_type("robot.geometry.Pose2D"), Some(&pose));
    assert_eq!(model.types.len(), 2);
}

#[test]
fn declarations_can_refer_to_later_types() {
    let model = load(
        "namespace a; record A { B b; C c = \"Y\"; } record B { long x = 1; } enum C { X, Y };",
    );
    let a = model.get_type("a.A").unwrap();
    assert_eq!(
        a.canonical_form(),
        r#"{"name":"a.A","type":"record","fields":[{"name":"b","type":{"name":"a.B","type":"record","fields":[{"name":"x","type":"long"}]}},{"name":"c","type":{"name":"a.C","type":"enum","symbols":["X","Y"]}}]}"#
    );
}

#[test]
fn optional_order_follows_default() {
    let model = load(
        r#"namespace a;
        record R {
          long? none;
          long? n = null;
          long? three = 3;
          union { long, null } explicit;
        }"#,
    );
    let avro = model.get_type("a.R").unwrap().to_avro().unwrap();
    let types: Vec<&Value> = avro["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["type"])
        .collect();
    assert_eq!(
        types,
        vec![
            &json!(["null", "long"]),
            &json!(["null", "long"]),
            &json!(["long", "null"]),
            &json!(["long", "null"])
        ]
    );
}

#[test]
fn bytes_default_is_base64_in_jidl_and_latin1_in_avsc() {
    let model = load(r#"namespace a; record R { bytes b = "AAEC"; }"#);
    let avro = model.get_type("a.R").unwrap().to_avro().unwrap();
    assert_eq!(avro["fields"][0]["default"], json!("\u{0}\u{1}\u{2}"));
}

#[test]
fn doc_comments_and_backquoted_names() {
    let model = load(
        r#"namespace a;
        /**
         * 複数行の
         * 説明
         */
        record R {
          /** フィールドの説明 */ long `record`;
          // ただのコメント
          /* ブロックコメント */ long y;
        }
        enum `E` { `enum`, B };"#,
    );
    let r = match model.get_type("a.R").unwrap() {
        DataType::Record(r) => r.clone(),
        _ => unreachable!(),
    };
    assert_eq!(r.doc.as_deref(), Some("複数行の\n説明"));
    assert_eq!(r.fields[0].name, "record");
    assert_eq!(r.fields[0].doc.as_deref(), Some("フィールドの説明"));
    assert_eq!(r.fields[1].doc, None);
    assert!(model.get_type("a.E").is_some());
}

#[test]
fn namespace_annotation_changes_type_namespace() {
    let model =
        load(r#"namespace a; @namespace("b.c") record R { long x; } record S { b.c.R r; }"#);
    assert!(model.get_type("b.c.R").is_some());
    assert!(model.get_type("a.S").is_some());
}

#[test]
fn process_and_container_signatures() {
    let model = load(
        r#"namespace a;
        record P { double x = 0.0; }
        /** 動く */
        process P move_to(/** 目標 */ P target, double speed = 1.0, P? hint = null);
        process image gray(image img = null);
        process void tick();
        container motor {
          /** モードを変える */
          container_process boolean set_mode(string mode = "idle");
        }"#,
    );
    assert_eq!(model.signatures.len(), 1);
    let s = serde_json::to_value(&model.signatures[0]).unwrap();
    let p = TypeSchema::from_data_type(model.get_type("a.P").unwrap()).unwrap();
    assert_eq!(
        s["processes"][0],
        json!({
            "type_name": "move_to",
            "description": "動く",
            "arguments": [
                {"name": "target", "type_name": "Object", "description": "目標", "schema": p},
                {"name": "speed", "type_name": "Float", "schema": TypeSchema::from_data_type(&DataType::Double).unwrap(), "default": 1.0},
                {"name": "hint", "type_name": "Object", "schema": TypeSchema::from_data_type(&DataType::optional(model.get_type("a.P").unwrap().clone())).unwrap(), "default": null},
            ],
            "output_schema": p,
        })
    );
    assert_eq!(s["processes"][1]["arguments"][0]["type_name"], "Image");
    assert_eq!(s["processes"][1]["output_schema"]["name"], "image");
    assert_eq!(s["processes"][2]["output_schema"]["name"], "null");
    assert_eq!(s["containers"][0]["type_name"], "motor");
    assert_eq!(
        s["containers"][0]["container_processes"][0]["description"],
        "モードを変える"
    );
}

#[test]
fn errors_have_positions() {
    let e = load_str("namespace a;\nrecord R {\n  long x\n}", "geo.jidl").unwrap_err();
    assert_eq!(
        e,
        IdlError::Syntax {
            file: "geo.jidl".to_owned(),
            line: 4,
            column: 1,
            message: "expected ';' but found '}'".to_owned(),
        }
    );
    assert!(e.to_string().starts_with("geo.jidl:4:1: syntax error"));
}

#[test]
fn invalid_declarations_are_errors() {
    let cases = [
        ("record R { long x; }", "expected 'namespace'"),
        ("namespace juiz.x; record R { long x; }", "reserved"),
        (
            "namespace a; record R { Unknown u; }",
            "unknown type 'Unknown'",
        ),
        (
            "namespace a; record R { S s; } record S { R r; }",
            "recursive",
        ),
        ("namespace a; record R { R r; }", "recursive"),
        ("namespace a; record R { image i; }", "image"),
        ("namespace a; record R { array<image> i; }", "image"),
        (
            "namespace a; record R { long x; long x; }",
            "declared twice",
        ),
        (
            "namespace a; record R { long x; } enum R { A };",
            "declared twice",
        ),
        (
            "namespace a; record R { long x = \"s\"; }",
            "Value does not match",
        ),
        (
            "namespace a; record R { union { null, long } x = 1; }",
            "first type",
        ),
        (
            "namespace a; record R { union { long, string } x; }",
            "cannot be in a union of records",
        ),
        // レコードの union (datatype.md §3.5・§9.2)
        (
            "namespace a; record A { long x; } record R { union { A } x; }",
            "two or more named records",
        ),
        (
            "namespace a; record A { long x; } record R { union { null, A, A } x; }",
            "in the union twice",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } record R { union { A?, B } x; }",
            "cannot contain an optional type",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } record R { union { null, A, B }? x; }",
            "already has null",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } record R { union { A, B } x = null; }",
            "null is not a branch",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } record R { union { A, B } x = {\"a.B\": {\"y\": 1}}; }",
            "first branch",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } record R { union { A, B } x = {\"x\": 1}; }",
            "not the full name of a record",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } union A { A, B };",
            "declared twice",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } union U { A, B }; union V { B, A }; union W { null, A, B };",
            "same records",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } union U { A, long };",
            "cannot be in a union of records",
        ),
        (
            "namespace a; record A { long x; } record B { long y; } record C { long z; } process union { A, B } f(); process union { A, C } g(); record FResult { long q; }",
            "also the name of a record",
        ),
        ("namespace a; record R { long?? x; }", "expected a name"),
        ("namespace a; enum E { A, B } = C;", "not a symbol"),
        ("namespace a; enum E { A, A };", "declared twice"),
        ("namespace a; process long f(null n);", "null alone"),
        (
            "namespace a; process long f(long n, long n);",
            "declared twice",
        ),
        (
            "namespace a; process long f(long n = \"x\");",
            "Value does not match",
        ),
        ("namespace a; process long f(void v);", "void"),
        ("namespace a; process image? f();", "image"),
        (
            "namespace a; @doc(\"x\") record R { long x; }",
            "unknown annotation",
        ),
        (
            "namespace a; @aliases([\"x\"]) process long f();",
            "annotations cannot be used",
        ),
        (
            "namespace a; record R { @namespace(\"b\") long x; }",
            "only @aliases",
        ),
        ("namespace a; record R { bytes b = \"!!\"; }", "base64"),
        (
            "namespace a; import idl \"x.jidl\"; record R { long x; }",
            "import cannot be used",
        ),
        (
            "namespace a; record R { long x; } namespace b;",
            "only one namespace",
        ),
        (
            "namespace a; record R { long x; } /* 閉じない",
            "unterminated comment",
        ),
    ];
    for (src, expected) in cases.iter() {
        let message = load_err(src);
        assert!(
            message.contains(expected),
            "{src}\n  => {message}\n  expected to contain: {expected}"
        );
    }
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("juiz_idl_test_{}_{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn imports_and_avsc_inputs() {
    let dir = temp_dir("imports");
    std::fs::write(
        dir.join("stamp.avsc"),
        r#"{"type":"record","name":"Stamp","namespace":"c","fields":[{"name":"sec","type":"long","default":0}]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("common.jidl"),
        "namespace c;\nimport schema \"stamp.avsc\";\nrecord H { Stamp s; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("main.jidl"),
        "namespace m;\nimport idl \"common.jidl\";\nrecord R { c.H h; c.Stamp s; }\n",
    )
    .unwrap();
    let model = load_files(&[dir.join("main.jidl")]).unwrap();
    let names: Vec<String> = model.types.iter().map(|t| t.display_name()).collect();
    assert_eq!(names, vec!["c.Stamp", "c.H", "m.R"]);
    assert_eq!(model.files.len(), 3);

    // .avsc を直接入力にしてもよい (仕様 §9.4)
    let model = load_files(&[dir.join("stamp.avsc")]).unwrap();
    assert_eq!(model.types.len(), 1);

    // import の循環
    std::fs::write(dir.join("x.jidl"), "namespace x;\nimport idl \"y.jidl\";\n").unwrap();
    std::fs::write(dir.join("y.jidl"), "namespace y;\nimport idl \"x.jidl\";\n").unwrap();
    let e = load_files(&[dir.join("x.jidl")]).unwrap_err().to_string();
    assert!(e.contains("circular"), "{e}");

    // 同じ完全名で中身の違う型
    std::fs::write(
        dir.join("dup.jidl"),
        "namespace c;\nimport idl \"common.jidl\";\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("dup2.jidl"),
        "namespace c;\nrecord H { long other; }\n",
    )
    .unwrap();
    let e = load_files(&[dir.join("dup.jidl"), dir.join("dup2.jidl")])
        .unwrap_err()
        .to_string();
    assert!(e.contains("defined twice"), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn generated_files() {
    let model = load(
        r#"namespace a.b;
        /** 点 */
        record P { double x = 0.0; long? n; bytes data = ""; map<array<int>> m = {}; any extra = null; }
        enum E { X, Y } = X;
        process P f(P p);"#,
    );
    let files = generate(&model, &OutputKind::ALL).unwrap();
    let paths: Vec<String> = files.iter().map(|f| f.path.display().to_string()).collect();
    assert_eq!(
        paths,
        vec![
            "a.b.P.avsc",
            "a.b.E.avsc",
            "a.b.P.schema.json",
            "a.b.E.schema.json",
            "a.b.processes.json",
            "a.b.rs",
            "juiz_idl.rs",
            "a.b.skeleton.rs",
            "a/__init__.py",
            "a/b/__init__.py",
            "a.b.skeleton.py",
            "a.b.h",
            "juiz_idl.h",
            "a.b.skeleton.cpp",
            "A/B.hs",
            "ABComponent.hs",
            "a/b.zig",
            "juiz_idl.zig",
            "a_b_component.zig",
            "juiz_idl.ts",
            "a.b.ts"
        ]
    );
    // .avsc は読み直すと同じ型になる
    let avsc: Value = serde_json::from_str(&files[0].contents).unwrap();
    assert_eq!(
        &DataType::from_avro(&avsc).unwrap(),
        model.get_type("a.b.P").unwrap()
    );
    assert!(files[0]
        .contents
        .starts_with("{\n  \"type\": \"record\",\n  \"name\": \"P\""));
    // JSON Schema
    let schema: Value = serde_json::from_str(&files[2].contents).unwrap();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["title"], "a.b.P");
    assert_eq!(schema["description"], "点");
    assert_eq!(schema["required"], json!(["n"]));
    assert_eq!(
        schema["properties"]["n"],
        json!({"anyOf": [{"type": "integer", "minimum": i64::MIN, "maximum": i64::MAX}, {"type": "null"}]})
    );
    assert_eq!(
        schema["properties"]["data"],
        json!({"type": "string", "contentEncoding": "base64", "default": ""})
    );
    assert_eq!(
        schema["properties"]["m"]["additionalProperties"]["items"]["maximum"],
        i32::MAX
    );
    assert_eq!(schema["properties"]["extra"], json!({"default": null}));
    assert_eq!(
        schema["x-juiz-fingerprint"],
        json!(model.get_type("a.b.P").unwrap().fingerprint())
    );
    let e: Value = serde_json::from_str(&files[3].contents).unwrap();
    assert_eq!(e["enum"], json!(["X", "Y"]));
    assert_eq!(e["default"], "X");
    // Rust
    assert!(files[5].contents.contains("pub struct P {"));
    assert!(files[5].contents.contains("pub enum E {"));
    assert!(files[6].contents.contains("pub mod a {"));
    assert!(files[6].contents.contains("include!(\"a.b.rs\");"));
}

#[test]
fn cli_writes_files_and_checks() {
    let dir = temp_dir("cli");
    let input = dir.join("t.jidl");
    std::fs::write(
        &input,
        "namespace t;\nrecord R { long x; }\nprocess R f();\n",
    )
    .unwrap();
    let out = dir.join("out");
    let args = juiz_idl::cli::IdlArgs {
        command: None,
        files: vec![input.clone()],
        out_dir: out.clone(),
        generators: vec![],
        check: false,
        import_dirs: vec![],
        externs: vec![],
    };
    juiz_idl::cli::run(&args).unwrap();
    assert!(out.join("t.R.avsc").exists());
    assert!(out.join("t.R.schema.json").exists());
    assert!(out.join("t.processes.json").exists());
    assert!(!out.join("t.rs").exists());
    let args = juiz_idl::cli::IdlArgs {
        generators: vec![juiz_idl::cli::Generator::Rust],
        ..args
    };
    juiz_idl::cli::run(&args).unwrap();
    assert!(out.join("t.rs").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// process / container 宣言の Rust の雛形 (仕様 §18)
#[test]
fn rust_skeleton() {
    let model = load(
        r#"namespace a.b;
        record P { long x = -1; }
        /** 説明 */
        process P make(long x = -1, string? note = null);
        container robot_arm { container_process void stop(); }"#,
    );
    let files = generate(&model, &[OutputKind::RustSkeleton]).unwrap();
    assert_eq!(files.len(), 1);
    let code = &files[0].contents;
    assert!(code.contains("pub fn make(x: i64, note: ::std::option::Option<::std::string::String>) -> JuizResult<crate::a::b::P>"), "{code}");
    assert!(code.contains("typed = \"all\""));
    assert!(
        code.contains(r#"default = "{\"note\":null,\"x\":-1}""#),
        "{code}"
    );
    assert!(code.contains("pub struct RobotArm {}"));
    assert!(
        code.contains("#[juiz_component_container_process(\n    container_type = \"robot_arm\"")
    );
    assert!(code.contains("robot_arm = [stop]"));
    assert!(code.contains("processes = [make]"));

    // 型だけで宣言のない名前空間は書き出さない。Rust のキーワードの名前はエラー
    assert!(generate(
        &load("namespace a; record R { long x; }"),
        &[OutputKind::RustSkeleton]
    )
    .unwrap()
    .is_empty());
    let keyword = load("namespace a; process long `loop`(long x);");
    let e = generate(&keyword, &[OutputKind::RustSkeleton])
        .unwrap_err()
        .to_string();
    assert!(e.contains("keyword"), "{e}");
}

/// Python・C++・Haskell の雛形 (仕様 §20.6・§21.6・§22.4、issue #468)
#[test]
fn other_language_skeletons() {
    let model = load(
        r#"namespace a.b;
        record P { long x = -1; }
        enum E { X, Y } = Y;
        /** Makes "q" */
        process P make(P p, long x = -1, string note = "n", E e = "X", array<double> xs = [], map<long> m);
        container robot_arm { container_process void stop(P p = {"x": 2}); container_process E get(); }"#,
    );
    let files = generate(
        &model,
        &[OutputKind::PythonSkeleton, OutputKind::CppSkeleton, OutputKind::HaskellSkeleton],
    )
    .unwrap();
    let paths: Vec<String> = files.iter().map(|f| f.path.display().to_string()).collect();
    assert_eq!(paths, ["a.b.skeleton.py", "a.b.skeleton.cpp", "ABComponent.hs"]);

    // Python: pyjuiz のデコレータと型注釈。既定値のある引数の後ろの型なしの引数は 0 を書く
    let py = &files[0].contents;
    assert!(py.contains("from juiz import juiz_container, juiz_container_process, juiz_process\n"), "{py}");
    assert!(py.contains("from a.b import E, P\n"), "{py}");
    assert!(
        py.contains("@juiz_process\ndef make(p: P, x: int = -1, note: str = \"n\", e: E = E.from_value(\"X\"), xs: list = [], m: dict = {}) -> P:\n    \"\"\"Makes \"q\\\"\"\"\"\n    raise NotImplementedError(\"write the body of make\")\n"),
        "{py}"
    );
    assert!(py.contains("class RobotArmState:"), "{py}");
    assert!(py.contains("@juiz_container\ndef robot_arm() -> RobotArmState:\n    return RobotArmState()\n"), "{py}");
    assert!(py.contains("@juiz_container_process(container_type=\"robot_arm\")\ndef stop(container: RobotArmState, p: P = P.from_value({\"x\": 2})) -> None:"), "{py}");
    assert!(py.contains("def get(container: RobotArmState) -> E:"), "{py}");

    // C++: cppjuiz のマニフェスト・関数・FACTORY
    let cpp = &files[1].contents;
    assert!(cpp.contains("// Makes \"q\"\nstatic auto make_manif = ProcessManifest(\"make\")\n    .description(\"Makes \\\"q\\\"\")\n    .add_typed_arg<::a::b::P>(\"p\", \"\")\n    .add_int_arg(\"x\", \"\", INT64_C(-1))\n    .add_string_arg(\"note\", \"\", \"n\")\n    .add_typed_arg_value<::a::b::E>(\"e\", \"\", juiz::Value(std::string(\"X\")))\n    .add_array_arg(\"xs\", \"\")\n    .add_object_arg(\"m\", \"\")\n    .returns<::a::b::P>();\n"), "{cpp}");
    assert!(cpp.contains("std::optional<::a::b::P> make(const ::a::b::P& p, int64_t x, const std::string& note, ::a::b::E e, const std::vector<juiz::Value>& xs, const juiz::Value& m) {\n    (void)p;\n"), "{cpp}");
    assert!(cpp.contains("    throw std::runtime_error(\"write the body of make\");\n}\nCOMPONENT_PROCESS_FACTORY(make_manif, make);\n"), "{cpp}");
    assert!(cpp.contains("std::optional<juiz::Value> stop(RobotArmState* container, const ::a::b::P& p) {"), "{cpp}");
    assert!(cpp.contains("COMPONENT_CONTAINER_PROCESS_FACTORY(RobotArmState, get_manif, get);"), "{cpp}");
    assert!(cpp.contains("        .add_container(robot_arm_manifest()\n            .add_process(stop_manifest())\n            .add_process(get_manifest()));\n}\nDEFINE_COMPONENT_MANIFEST_ENTRY_POINT(a_b_component_manifest)"), "{cpp}");

    // Haskell: マニフェストと関数の組、juizComponent
    let hs = &files[2].contents;
    assert!(hs.contains("module ABComponent () where"), "{hs}");
    assert!(hs.contains("import qualified A.B\n"), "{hs}");
    assert!(hs.contains("  & addTypedArgNoDefault (Proxy :: Proxy A.B.P) \"p\" \"\"\n  & addIntArg \"x\" \"\" (-1)\n  & addStringArg \"note\" \"\" \"n\"\n  & addTypedArgValue (Proxy :: Proxy A.B.E) \"e\" \"\" (JV.JString \"X\")\n  & addArg \"Array\" \"xs\" \"\" (JV.JArray [])\n  & addArg \"Object\" \"m\" \"\" (JV.JNull)\n"), "{hs}");
    assert!(hs.contains("make_process :: A.B.P -> HI.Int64 -> HT.Text -> A.B.E -> [Double] -> HM.Map HT.Text HI.Int64 -> A.B.P\nmake_process _p _x _note _e _xs _m = error \"write the body of make\""), "{hs}");
    assert!(hs.contains("stop_process :: RobotArmState -> A.B.P -> IO ()"), "{hs}");
    assert!(hs.contains("juizComponent 'a_b_component\n  [ componentProcess 'make_process 'make_manifest\n  , componentContainer 'robot_arm_create 'robot_arm_manifest\n  , componentContainerProcess 'stop_process 'stop_manifest\n  , componentContainerProcess 'get_process 'get_manifest\n  ]\n"), "{hs}");

    // 書けないもの: Python は既定値のある引数の後ろの既定値の無い record、Python・C++ は bytes と T?
    let order = load("namespace o; record R { long x; } process long f(long a = 1, o.R r);");
    let e = generate(&order, &[OutputKind::PythonSkeleton]).unwrap_err().to_string();
    assert!(e.contains("f: argument r has no default but comes after a"), "{e}");
    assert!(generate(&order, &[OutputKind::CppSkeleton, OutputKind::HaskellSkeleton]).is_ok());
    for (decl, what) in [("process long f(bytes b);", "argument b: bytes"), ("process long? f();", "return value: long?")] {
        let m = load(&format!("namespace o; {decl}"));
        for kind in [OutputKind::PythonSkeleton, OutputKind::CppSkeleton] {
            let e = generate(&m, &[kind]).unwrap_err().to_string();
            assert!(e.contains(&format!("f {what} is not supported")), "{kind:?} {e}");
        }
        assert!(generate(&m, &[OutputKind::HaskellSkeleton]).is_ok());
    }
    // 同じ名前になるもの (Container と Process が同じ型名)
    let same = load("namespace o; process long arm(); container arm {}");
    for kind in [OutputKind::PythonSkeleton, OutputKind::CppSkeleton, OutputKind::HaskellSkeleton] {
        let e = generate(&same, &[kind]).unwrap_err().to_string();
        assert!(e.contains("both become"), "{kind:?} {e}");
    }
}

/// Zig の雛形 (仕様 §26.4)
#[test]
fn zig_skeleton() {
    let model = load(
        r#"namespace a.b;
        record P { long x = -1; }
        enum E { X, Y } = Y;
        /** Makes "q" */
        process P make(P p, long x = -1, string note = "n", E e = "X", array<double> xs = [], map<long> m, image img);
        container robot_arm { container_process void stop(P p = {"x": 2}); container_process E get(); }"#,
    );
    let files = generate(&model, &[OutputKind::ZigSkeleton]).unwrap();
    let paths: Vec<String> = files.iter().map(|f| f.path.display().to_string()).collect();
    assert_eq!(paths, ["a_b_component.zig"]);
    let zig = &files[0].contents;
    assert!(zig.contains("const juiz = @import(\"juiz\");\nconst types = @import(\"juiz_types\");\n"), "{zig}");
    assert!(
        zig.contains("/// Makes \"q\"\nfn make(args: struct { p: types.a.b.P, x: i64 = -1, note: []const u8 = \"n\", e: types.a.b.E = .x, xs: juiz.Value = .{ .array = &.{} }, m: juiz.Value, img: juiz.Image }) !types.a.b.P {\n    _ = args;\n    // write the body of make\n    return error.NotImplemented;\n}\n"),
        "{zig}"
    );
    assert!(zig.contains("pub const RobotArmState = struct {};\n"), "{zig}");
    assert!(zig.contains("fn robot_arm_create() RobotArmState {\n    return .{};\n}\n"), "{zig}");
    assert!(zig.contains("fn stop(self: *RobotArmState, args: struct { p: types.a.b.P = .{ .x = 2 } }) !void {\n    _ = self;\n    _ = args;\n"), "{zig}");
    assert!(zig.contains("fn get(self: *RobotArmState) !types.a.b.E {"), "{zig}");
    assert!(zig.contains("        .type_name = \"a_b\",\n        .parts = .{\n            juiz.processPart(make, .{ .type_name = \"make\", .description = \"Makes \\\"q\\\"\", .args = .{ .p = \"\", .x = \"\", .note = \"\", .e = \"\", .xs = \"\", .m = \"\", .img = \"\" } }),\n            juiz.containerPart(robot_arm_create, .{ .type_name = \"robot_arm\" }),\n            juiz.containerProcessPart(stop, .{ .type_name = \"stop\", .container_type = \"robot_arm\", .args = .{ .p = \"\" } }),\n            juiz.containerProcessPart(get, .{ .type_name = \"get\", .container_type = \"robot_arm\" }),\n"), "{zig}");

    // 書けないもの: zigjuiz の引数にならない bytes と T?。同じ型名・同じ名前になるもの
    for decl in ["process long f(bytes b);", "process long f(long? b);"] {
        let e = generate(&load(&format!("namespace o; {decl}")), &[OutputKind::ZigSkeleton]).unwrap_err().to_string();
        assert!(e.contains("process f argument 'b'") && e.contains("cannot be an argument"), "{e}");
    }
    let e = generate(&load("namespace o; process long arm(); container arm {}"), &[OutputKind::ZigSkeleton]).unwrap_err().to_string();
    assert!(e.contains("both become the type name arm"), "{e}");
    let e = generate(&load("namespace o; process long arm_create(); container arm {}"), &[OutputKind::ZigSkeleton]).unwrap_err().to_string();
    assert!(e.contains("both become the Zig name arm_create"), "{e}");
    let e = generate(&load("namespace o; process long types();"), &[OutputKind::ZigSkeleton]).unwrap_err().to_string();
    assert!(e.contains("which the skeleton uses"), "{e}");
}

/// Zig の型 (仕様 §26)
#[test]
fn zig_code() {
    let model = load(
        r#"namespace a.b;
        /** 点 */
        record Q { long y = -9223372036854775808; /** 名前 */ string frame_id = "k\"あ"; }
        record P { Q q; array<Q> qs = []; long? x = null; map<double?> m = {"k": null}; bytes data = "AP8="; any extra = {"a": [1, true]}; int `error` = 0; float f = 1; }
        enum E { X, HighSpeed } = HighSpeed;"#,
    );
    let files = generate(&model, &[OutputKind::Zig]).unwrap();
    let paths: Vec<String> = files.iter().map(|f| f.path.display().to_string()).collect();
    assert_eq!(paths, vec!["a/b.zig", "juiz_idl.zig"]);
    let code = &files[0].contents;
    assert!(code.starts_with("// @generated by juiz-idl"), "{code}");
    assert!(code.contains("const juiz = @import(\"juiz\");\n"), "{code}");
    // record は素の struct。フィールド名は IDL のまま (キーワードは @"..."、ASCII 以外の文字はそのまま)
    assert!(code.contains("/// 点\npub const Q = struct {\n    y: i64 = -9223372036854775808,\n    /// 名前\n    frame_id: []const u8 = \"k\\\"あ\",\n"), "{code}");
    assert!(code.contains("    q: Q,\n    qs: []const Q = &.{},\n    x: ?i64 = null,\n    m: juiz.Map(?f64) = .{ .entries = &.{.{ .key = \"k\", .value = null }} },\n    data: juiz.Bytes = .{ .data = \"\\x00\\xff\" },\n    extra: juiz.Value = .{ .object = &.{.{ .key = \"a\", .value = .{ .array = &.{ .{ .int = 1 }, .{ .bool = true } } } }} },\n    @\"error\": i32 = 0,\n    f: f32 = 1.0,\n"), "{code}");
    // 型の情報 (完全名・指紋・スキーマ)
    let fp = model.get_type("a.b.Q").unwrap().fingerprint();
    assert!(code.contains(&format!("    pub const juiz_type: juiz.TypeInfo = .{{\n        .name = \"a.b.Q\",\n        .fingerprint = \"{fp}\",\n        .avro = ")), "{code}");
    // 列挙の記号は snake_case の小文字。記号の文字列は symbols、既定値は juiz_default
    assert!(code.contains("pub const E = enum {\n    x,\n    high_speed,\n\n    /// 列挙の既定値 (知らない記号を読んだときの値、仕様 §4)\n    pub const juiz_default: E = .high_speed;\n"), "{code}");
    assert!(code.contains("        .symbols = &.{ \"X\", \"HighSpeed\" },\n"), "{code}");
    assert_eq!(files[1].contents.lines().filter(|l| !l.starts_with("//")).collect::<Vec<_>>(), ["pub const a = struct {", "    pub const b = @import(\"a/b.zig\");", "};"]);

    // 名前空間をまたぐ参照は相対パスの @import。親と子の名前空間がどちらもファイルを持つときは、親が子を読み込む
    let model = load(
        r#"namespace a; record A { long x; }
        @namespace("a.c") record B { a.A a; }"#,
    );
    let files = generate(&model, &[OutputKind::Zig]).unwrap();
    let get = |p: &str| &files.iter().find(|f| f.path.to_str() == Some(p)).unwrap().contents;
    assert!(get("a/c.zig").contains("const @\"a\" = @import(\"../a.zig\");\n"), "{}", get("a/c.zig"));
    assert!(get("a/c.zig").contains("    a: @\"a\".A,\n"), "{}", get("a/c.zig"));
    assert!(get("a.zig").contains("pub const c = @import(\"a/c.zig\");\n"), "{}", get("a.zig"));
    assert!(get("juiz_idl.zig").contains("pub const a = @import(\"a.zig\");\n"), "{}", get("juiz_idl.zig"));

    // 書けないもの: 生成するコードの名前との重なり、記号の重なり
    for (src, msg) in [
        ("namespace a; record juiz { long x; }", "used by the generated Zig code"),
        ("namespace std.a; record R { long x; }", "used by the generated Zig code"),
        ("namespace a; record R { long juiz_type; }", "which the generated code uses"),
        ("namespace a; enum E { HighSpeed, high_speed } = HighSpeed;", "both become the Zig name 'high_speed'"),
        ("namespace a; record c { long x; } @namespace(\"a.c\") record D { long y; }", "both become the Zig name 'c'"),
    ] {
        let e = generate(&load(src), &[OutputKind::Zig]).unwrap_err().to_string();
        assert!(e.contains(msg), "{src}: {e}");
    }
}

/// Python の型と client stub (仕様 §20)
#[test]
fn python_code() {
    let model = load(
        r#"namespace a.b;
        record P { long x = -1; bytes data = ""; string `from` = "f"; long to_value = 0; }
        enum E { X, None, mro } = X;
        /** 作る */
        process P make(long x = -1, P base, E? e = null);
        container robot_arm { container_process void stop(P self); }"#,
    );
    let files = generate(&model, &[OutputKind::Python]).unwrap();
    let paths: Vec<String> = files.iter().map(|f| f.path.display().to_string()).collect();
    assert_eq!(paths, vec!["a/__init__.py", "a/b/__init__.py"]);
    assert!(files[0].contents.starts_with("# @generated by juiz-idl"));
    let code = &files[1].contents;
    assert!(
        code.contains("@_dataclasses.dataclass(kw_only=True)\nclass P:"),
        "{code}"
    );
    // 直接書ける既定値はリテラル、それ以外は default_factory
    assert!(code.contains("    x: int = -1\n"), "{code}");
    assert!(code.contains("data: bytes = _dataclasses.field(default_factory=lambda: _jt.field_default(P, \"data\"))"), "{code}");
    // キーワードとメソッドの名前は末尾に _ (辞書のキーは元の名前)
    assert!(code.contains("    from_: str = \"f\"\n"), "{code}");
    assert!(
        code.contains("(\"to_value\", \"to_value_\", _jt.Long, 0)"),
        "{code}"
    );
    assert!(
        code.contains("    None_ = \"None\"\n    mro_ = \"mro\"\n"),
        "{code}"
    );
    // 型参照は .avsc と同じ指紋
    let fp = model.get_type("a.b.P").unwrap().fingerprint();
    assert!(
        code.contains(&format!("\"fingerprint\": \"{fp}\"")),
        "{code}"
    );
    // client stub。既定値のある引数より後ろはキーワード引数
    assert!(code.contains("class MakeClient:"), "{code}");
    assert!(
        code.contains("def __call__(self, x: int = -1, *, base: P, e: E | None = None) -> P:"),
        "{code}"
    );
    assert!(code.contains("class RobotArmClient:"), "{code}");
    assert!(code.contains("def stop(self, self_: P) -> None:"), "{code}");
    assert!(
        code.contains("(\"self\", self_, _jt.Record(lambda: P))"),
        "{code}"
    );

    // 名前空間をまたぐ参照は別名の import
    let model = load(
        r#"namespace c; record Q { long y; }
        @namespace("d") record R { c.Q q; }"#,
    );
    let files = generate(&model, &[OutputKind::Python]).unwrap();
    let d = files
        .iter()
        .find(|f| f.path.to_str() == Some("d/__init__.py"))
        .unwrap();
    assert!(d.contents.contains("import c as _ns_c\n"), "{}", d.contents);
    assert!(d.contents.contains("    q: _ns_c.Q\n"), "{}", d.contents);

    // 書き出せない名前
    let model = load("namespace a; record None { long x; }");
    assert!(generate(&model, &[OutputKind::Python]).is_err());
    let model = load("namespace a; container c { container_process void proxy(); }");
    assert!(generate(&model, &[OutputKind::Python]).is_err());
    let model = load("namespace a; record MakeClient { long x; } process MakeClient make();");
    assert!(generate(&model, &[OutputKind::Python]).is_err());
}

/// bindings/pyjuiz/test/gen は test_package/idl/geometry.jidl と nav.jidl (レコードの union) から作った Python のコード。
/// pyjuiz のテストと juiz_core の Python のテストが使う。生成器を変えたら
/// `JUIZ_IDL_UPDATE_PYTHON_GEN=1 cargo test -p juiz_idl --test idl_test python_gen_is_up_to_date` で作り直す
#[test]
fn python_gen_is_up_to_date() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let model = load_files(&[
        root.join("test_package/idl/geometry.jidl"),
        root.join("test_package/idl/nav.jidl"),
    ])
    .unwrap();
    let files = generate(&model, &[OutputKind::Python]).unwrap();
    let gen = root.join("../bindings/pyjuiz/test/gen");
    if std::env::var_os("JUIZ_IDL_UPDATE_PYTHON_GEN").is_some() {
        let _ = std::fs::remove_dir_all(&gen);
        juiz_idl::write_files(&files, &gen).unwrap();
    }
    for f in files.iter() {
        let path = gen.join(&f.path);
        // Windows の git は改行を CRLF にして取り出すことがあるので揃えて比べる
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            on_disk == f.contents,
            "{} is out of date; regenerate with JUIZ_IDL_UPDATE_PYTHON_GEN=1",
            path.display()
        );
    }
}

#[test]
fn cpp_code() {
    let model = load(
        r#"namespace a.b;
        record Q { long y = -9223372036854775808; }
        record P { Q q; array<Q> qs = []; long? x = null; string `class` = "k\"あ"; double d = 2; }
        enum E { X, delete } = delete;"#,
    );
    let files = generate(&model, &[OutputKind::Cpp]).unwrap();
    let paths: Vec<String> = files.iter().map(|f| f.path.display().to_string()).collect();
    assert_eq!(paths, vec!["a.b.h", "juiz_idl.h"]);
    let code = &files[0].contents;
    assert!(code.starts_with("// @generated by juiz-idl"));
    // 参照される Q が先に来る
    let q = code.find("struct Q {").unwrap();
    let p = code.find("struct P {").unwrap();
    assert!(q < p, "{code}");
    assert!(
        code.contains("int64_t y{(-INT64_C(9223372036854775807) - 1)};"),
        "{code}"
    );
    assert!(code.contains("::a::b::Q q{};"), "{code}");
    assert!(
        code.contains("std::optional<int64_t> x{std::nullopt};"),
        "{code}"
    );
    // キーワードの名前は末尾に _。辞書のキーは元の名前
    assert!(
        code.contains("std::string class_{\"k\\\"\\343\\201\\202\"};"),
        "{code}"
    );
    assert!(
        code.contains("m.emplace(\"class\", type_traits<std::string>::to_value(v.class_));"),
        "{code}"
    );
    assert!(code.contains("double d{2.0};"), "{code}");
    assert!(
        code.contains("enum class E {\n    X,\n    delete_,\n};"),
        "{code}"
    );
    assert!(code.contains("return ::a::b::E::delete_;"), "{code}");
    assert!(code.contains("static constexpr bool native = true;"));
    assert!(code.contains(&format!("juiz-idl-{}", env!("CARGO_PKG_VERSION"))));
    assert_eq!(files[1].contents.lines().last(), Some("#include \"a.b.h\""));

    // 名前空間をまたぐ参照はヘッダを読み込む。互いに参照するとヘッダが書けない
    let model = load(
        r#"namespace a; record A { long x; }
        @namespace("b") record B { a.A a; }"#,
    );
    let files = generate(&model, &[OutputKind::Cpp]).unwrap();
    let b = files
        .iter()
        .find(|f| f.path.to_str() == Some("b.h"))
        .unwrap();
    assert!(b.contents.contains("#include \"a.h\""), "{}", b.contents);
    let model = load(
        r#"namespace a; record A { b.B? b = null; }
        @namespace("b") record B { a.C c; }
        record C { long x; }"#,
    );
    let e = generate(&model, &[OutputKind::Cpp])
        .unwrap_err()
        .to_string();
    assert!(e.contains("refer to each other"), "{e}");
    // 型の名前にキーワードは使えない
    let e = generate(
        &load("namespace a; record union_ { long x; } @namespace(\"class\") record R { long x; }"),
        &[OutputKind::Cpp],
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("'class'"), "{e}");
}

#[test]
fn haskell_code() {
    let model = load(
        r#"namespace a.b;
        /** 点 */
        record Q { long y = -9223372036854775808; /** 名前 */ string frame_id = "k\"あ"; }
        record P { Q q; array<Q> qs = []; long? x = null; map<double?> m = {}; bytes data = ""; any extra = null; }
        enum E { X, delete } = delete;"#,
    );
    let files = generate(&model, &[OutputKind::Haskell]).unwrap();
    let paths: Vec<String> = files.iter().map(|f| f.path.display().to_string()).collect();
    assert_eq!(paths, vec!["A/B.hs"]);
    let code = &files[0].contents;
    assert!(code.contains("-- @generated by juiz-idl"), "{code}");
    assert!(
        code.contains("module A.B\n  ( Q (..)\n  , defaultQ\n  , P (..)\n  , E (..)\n  ) where"),
        "{code}"
    );
    // フィールドの関数名は型名 + フィールド名 (camelCase)
    assert!(
        code.contains("  { qY :: HI.Int64\n  , qFrameId :: HT.Text\n    -- ^ 名前\n  }"),
        "{code}"
    );
    assert!(code.contains("  , pQs :: [Q]\n  , pX :: Maybe HI.Int64\n  , pM :: HM.Map HT.Text (Maybe Double)\n  , pData :: HB.ByteString\n  , pExtra :: JV.Value\n"), "{code}");
    // 既定値は辞書の表し方。文字列の ASCII 以外はエスケープする
    assert!(
        code.contains("<$> JT.field o \"y\" (Just (JV.JInt (-9223372036854775808)))"),
        "{code}"
    );
    assert!(
        code.contains("<*> JT.field o \"frame_id\" (Just (JV.JString \"k\\\"\\12354\\&\"))"),
        "{code}"
    );
    assert!(code.contains("<$> JT.field o \"q\" Nothing"), "{code}");
    // 列挙は型名 + 記号の構築子。知らない記号は既定値
    assert!(code.contains("data E\n  = EX\n  | EDelete\n"), "{code}");
    assert!(
        code.contains("[(\"X\", EX), (\"delete\", EDelete)] (Just EDelete)"),
        "{code}"
    );
    assert!(
        code.contains("instance JT.JuizType P where\n  juizType _ = typeInfoP"),
        "{code}"
    );
    // すべてのフィールドに既定値がある record だけ default<型名> を作る
    assert!(code.contains("defaultQ :: Q"), "{code}");
    assert!(!code.contains("defaultP"), "{code}");

    // 名前空間をまたぐ参照は import qualified。互いに参照するとモジュールが書けない
    let model = load(
        r#"namespace a; record A { long x; }
        @namespace("b") record B { a.A a; }"#,
    );
    let files = generate(&model, &[OutputKind::Haskell]).unwrap();
    let b = files
        .iter()
        .find(|f| f.path.to_str() == Some("B.hs"))
        .unwrap();
    assert!(
        b.contents.contains("import qualified A\n"),
        "{}",
        b.contents
    );
    assert!(b.contents.contains("bA :: A.A"), "{}", b.contents);
    let model = load(
        r#"namespace a; record A { b.B? b = null; }
        @namespace("b") record B { a.C c; }
        record C { long x; }"#,
    );
    let e = generate(&model, &[OutputKind::Haskell])
        .unwrap_err()
        .to_string();
    assert!(e.contains("refer to each other"), "{e}");
    // Haskell で同じ名前になるものはエラー
    let e = generate(
        &load("namespace a; record R { long frame_id; long frameId; }"),
        &[OutputKind::Haskell],
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("'rFrameId'"), "{e}");
    let e = generate(
        &load("namespace a; enum Maybe { X } = X;"),
        &[OutputKind::Haskell],
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("'Maybe'"), "{e}");
    let e = generate(
        &load("namespace a._b; record R { long x; }"),
        &[OutputKind::Haskell],
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("'_b'"), "{e}");
}

#[test]
fn typescript_code() {
    let model = load(
        r#"namespace a.b;
        /** 点 */
        record Q { long y = -1; /** 名前 */ string frame_id = "k\"あ"; }
        record P { Q q; array<Q?> qs = []; long? x = null; map<double> m = {}; bytes data = ""; any extra = null; E e = "X"; }
        enum E { X, delete } = delete;"#,
    );
    let files = generate(&model, &[OutputKind::TypeScript]).unwrap();
    let paths: Vec<String> = files.iter().map(|f| f.path.display().to_string()).collect();
    assert_eq!(paths, vec!["juiz_idl.ts", "a.b.ts"]);
    assert!(files[0].contents.contains("export interface TypeSchema {"));
    let code = &files[1].contents;
    assert!(code.contains("// @generated by juiz-idl"), "{code}");
    assert!(
        code.contains("import type { TypeSchema } from \"./juiz_idl.js\";\n"),
        "{code}"
    );
    assert!(
        code.contains(
            "/** 点 */\nexport interface Q {\n  y: number;\n  /** 名前 */\n  frame_id: string;\n}"
        ),
        "{code}"
    );
    assert!(code.contains("  q: Q;\n  qs: (Q | null)[];\n  x: number | null;\n  m: Record<string, number | \"NaN\" | \"Infinity\" | \"-Infinity\">;\n  data: string;\n  extra: unknown;\n  e: E;\n"), "{code}");
    // 既定値は辞書の表し方。すべてのフィールドに既定値がある record だけ default<型名> を作る
    assert!(
        code.contains("export function defaultQ(): Q {\n  return {\n    y: -1,\n    frame_id: \"k\\\"あ\",\n  };\n}"),
        "{code}"
    );
    assert!(!code.contains("defaultP"), "{code}");
    assert!(
        code.contains("export type E = \"X\" | \"delete\";"),
        "{code}"
    );
    assert!(
        code.contains("export const ESymbols: readonly E[] = [\"X\", \"delete\"];"),
        "{code}"
    );
    // 型参照の指紋は .avsc と同じ
    let fp = model.get_type("a.b.P").unwrap().fingerprint();
    assert!(
        code.contains(&format!(
            "export const PType: TypeSchema = {{\n  name: \"a.b.P\",\n  fingerprint: \"{fp}\","
        )),
        "{code}"
    );

    // 名前空間をまたぐ参照は import type。互いに参照してもよい
    let model = load(
        r#"namespace a; record A { b.B? b = null; }
        @namespace("b") record B { a.C? c = null; }
        record C { long x; }"#,
    );
    let files = generate(&model, &[OutputKind::TypeScript]).unwrap();
    let b = files
        .iter()
        .find(|f| f.path.to_str() == Some("b.ts"))
        .unwrap();
    assert!(
        b.contents.contains("import type * as a from \"./a.js\";\n"),
        "{}",
        b.contents
    );
    assert!(b.contents.contains("  c: a.C | null;\n"), "{}", b.contents);
    // TypeScript で使えない名前・重なる名前はエラー
    let e = generate(
        &load("namespace a; enum string { X } = X;"),
        &[OutputKind::TypeScript],
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("'string'"), "{e}");
    let e = generate(
        &load("namespace a; record ZType { long x = 0; } record defaultZ { long x; }"),
        &[OutputKind::TypeScript],
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("'defaultZType'"), "{e}");
}

#[test]
fn jidl_round_trip() {
    let model = load(
        r#"namespace a.b;
        /** 点 */
        @aliases(["OldQ"]) record Q { long y = -1; /** 名前 */ string `record` = "k\"あ"; }
        record P { Q q; array<Q?> qs = []; long? x = null; double? d = 1.5; array<union { double, null }> ds = []; map<double> m = {};
          bytes data = "AAE="; any extra = null; E e = "delete"; @aliases(["w"]) c.W? w = null; }
        enum E { X, delete } = delete;
        @namespace("c") record W { int `int` = 0; }"#,
    );
    let p = model.get_type("a.b.P").unwrap();
    let text = juiz_idl::to_jidl(p);
    assert!(
        text.starts_with("namespace a.b;\n\nrecord P {\n  Q q;\n"),
        "{text}"
    );
    assert!(
        text.contains("  double? d = 1.5;\n  array<union { double, null }> ds = [];\n"),
        "{text}"
    );
    assert!(
        text.contains("  @aliases([\"w\"]) c.W? w = null;\n"),
        "{text}"
    );
    assert!(
        text.contains("@namespace(\"c\")\nrecord W {\n  int `int` = 0;\n}"),
        "{text}"
    );
    assert!(text.contains("enum E { X, delete } = delete;"), "{text}");
    // 読み直すと同じ型 (指紋・既定値・doc・別名も同じ)
    let again = load(&text);
    assert_eq!(again.get_type("a.b.P").unwrap(), p, "{text}");
    let q = model.get_type("a.b.Q").unwrap();
    assert_eq!(load(&juiz_idl::to_jidl(q)).get_type("a.b.Q").unwrap(), q);
}

/// 組み込みの標準の型 juiz_std (仕様 §24.4)
#[test]
fn builtin_std_types() {
    // コマンドの入力にも import にも書ける
    let model = load_files(&["juiz_std/sensor.jidl"]).unwrap();
    for name in [
        "juiz_std.common.Header",
        "juiz_std.geometry.Quaternion",
        "juiz_std.sensor.ImageInfo",
    ] {
        assert!(model.get_type(name).is_some(), "{name}");
    }
    // 組み込みのファイルは rerun-if-changed に出さない
    assert!(model.files.is_empty());
    // すべてのフィールドに既定値がある (引数を省いても作れる)
    for t in model.types.iter() {
        let v = juiz_types::read_value(t, &serde_json::json!({}), "").unwrap();
        assert!(v.is_object(), "{}", t.display_name());
    }
    let q = model.get_type("juiz_std.geometry.Quaternion").unwrap();
    assert_eq!(
        juiz_types::read_value(q, &serde_json::json!({}), "").unwrap(),
        serde_json::json!({"x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0})
    );

    let dir = temp_dir("builtin_std_types");
    let input = dir.join("robot.jidl");
    std::fs::write(
        &input,
        "namespace my.robot;\nimport idl \"juiz_std/geometry.jidl\";\nrecord Goal { juiz_std.geometry.Pose2D pose; }\n",
    )
    .unwrap();
    let model = load_files(&[&input]).unwrap();
    assert!(model.get_type("juiz_std.common.Time").is_some());
    assert_eq!(model.files, vec![input.clone()]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// import の探し先 -I と JUIZ_IDL_PATH (仕様 §24.1)
#[test]
fn import_dirs() {
    let dir = temp_dir("import_dirs");
    let lib = dir.join("lib");
    std::fs::create_dir_all(lib.join("vendor")).unwrap();
    std::fs::write(
        lib.join("vendor/types.jidl"),
        "namespace vendor;\nrecord V { long v = 0; }\n",
    )
    .unwrap();
    let app = dir.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let input = app.join("app.jidl");
    std::fs::write(
        &input,
        "namespace app;\nimport idl \"vendor/types.jidl\";\nrecord A { vendor.V v; }\n",
    )
    .unwrap();
    let err = load_files(&[&input]).unwrap_err().to_string();
    assert!(err.contains("app.jidl:2:1"), "{err}");
    assert!(err.contains("'vendor/types.jidl' is not found"), "{err}");
    let options = juiz_idl::LoadOptions {
        import_dirs: vec![lib.clone()],
    };
    let model = juiz_idl::load_files_with(&[&input], &options).unwrap();
    assert!(model.get_type("vendor.V").is_some());
    assert_eq!(model.files.len(), 2);

    // 相対パスにあるものが先
    std::fs::create_dir_all(app.join("vendor")).unwrap();
    std::fs::write(
        app.join("vendor/types.jidl"),
        "namespace vendor;\nrecord V { long v = 1; }\n",
    )
    .unwrap();
    let model = juiz_idl::load_files_with(&[&input], &options).unwrap();
    assert_eq!(
        model.files,
        vec![input.clone(), app.join("vendor/types.jidl")]
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// --extern: ほかのパッケージが持っている名前空間 (仕様 §24.2)
#[test]
fn extern_namespaces() {
    use juiz_idl::{generate_with, ExternNamespace, GenerateOptions};
    let dir = temp_dir("extern_namespaces");
    let input = dir.join("robot.jidl");
    std::fs::write(
        &input,
        "namespace my.robot;\nimport idl \"juiz_std/geometry.jidl\";\n\
         record Goal { juiz_std.geometry.Pose2D pose; juiz_std.common.Header header; }\n\
         process Goal plan(juiz_std.geometry.Pose2D start);\n",
    )
    .unwrap();
    let model = load_files(&[&input]).unwrap();
    let options = GenerateOptions {
        externs: vec![ExternNamespace::parse("juiz_std=::juiz_std_types::juiz_std").unwrap()],
        ..Default::default()
    };
    let files = generate_with(
        &model,
        &[
            OutputKind::Avsc,
            OutputKind::Rust,
            OutputKind::RustSkeleton,
            OutputKind::Python,
        ],
        &options,
    )
    .unwrap();
    let paths: Vec<String> = files
        .iter()
        .map(|f| f.path.to_str().unwrap().replace('\\', "/"))
        .collect();
    assert!(paths.iter().all(|p| !p.contains("juiz_std")), "{paths:?}");
    assert!(paths.contains(&"my.robot.Goal.avsc".to_owned()));
    let rust = &files[paths.iter().position(|p| p == "my.robot.rs").unwrap()].contents;
    assert!(
        rust.contains("pub pose: ::juiz_std_types::juiz_std::geometry::Pose2D,"),
        "{rust}"
    );
    assert!(
        rust.contains("pub header: ::juiz_std_types::juiz_std::common::Header,"),
        "{rust}"
    );
    let tree = &files[paths.iter().position(|p| p == "juiz_idl.rs").unwrap()].contents;
    assert!(!tree.contains("juiz_std"), "{tree}");
    let skeleton = &files[paths
        .iter()
        .position(|p| p == "my.robot.skeleton.rs")
        .unwrap()]
    .contents;
    assert!(
        skeleton.contains("start: ::juiz_std_types::juiz_std::geometry::Pose2D"),
        "{skeleton}"
    );
    let python = &files[paths
        .iter()
        .position(|p| p == "my/robot/__init__.py")
        .unwrap()]
    .contents;
    assert!(
        python.contains("import juiz_std.geometry as _ns_juiz_std_geometry"),
        "{python}"
    );

    // Rust のパスがなければ Rust は書けない (ほかの言語は書ける)
    let options = GenerateOptions {
        externs: vec![ExternNamespace::parse("juiz_std").unwrap()],
        ..Default::default()
    };
    let err = generate_with(&model, &[OutputKind::Rust], &options)
        .unwrap_err()
        .to_string();
    assert!(err.contains("extern namespace 'juiz_std'"), "{err}");
    generate_with(&model, &[OutputKind::Python, OutputKind::Cpp], &options).unwrap();

    // 名前空間の境目で区切る
    let e = ExternNamespace::parse("juiz_std").unwrap();
    assert!(e.contains("juiz_std") && e.contains("juiz_std.geometry"));
    assert!(!e.contains("juiz_std2"));
    assert!(ExternNamespace::parse("a..b").is_err());
    assert!(ExternNamespace::parse("=::x").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 組み込みの標準の型の指紋。型を変えると、使っているどの言語のパッケージとも合わなくなるので、
/// 既存の型は変えない (足すのはよい)。型を足したらここにも足す
#[test]
fn std_type_fingerprints_are_fixed() {
    let model = load_files(&[
        "juiz_std/common.jidl",
        "juiz_std/geometry.jidl",
        "juiz_std/sensor.jidl",
        "juiz_std/model.jidl",
    ])
    .unwrap();
    let actual: Vec<String> = model
        .types
        .iter()
        .map(|t| format!("{}@{}", t.display_name(), t.fingerprint()))
        .collect();
    let expected = [
        "juiz_std.common.Time@sha256:60b9738d95bbcc060efc5047b35c4cc5549e08d0f26635868053dc039182caf8",
        "juiz_std.common.Duration@sha256:12e53f59d4f1c3a2f7084f70aff8e25b493830fd7a570433c437c2da77de3a58",
        "juiz_std.common.Header@sha256:d3c0852618c8a44bbc403254d0bdc755b51263e232e07e1f72644479c958893c",
        "juiz_std.geometry.Point2D@sha256:ca28f67e7249e8fed4f3372a6c2120da34fda371523a8f6553d25c1c1d0167da",
        "juiz_std.geometry.Point3D@sha256:9dd48fe5ef662d3f012373f3e261c60c96e4d4167234bede618aa71919243d02",
        "juiz_std.geometry.Vector2@sha256:c00c8ec341be989b72b0a73cacdc6d4ac3057b5895d2dd86a42d2160b2c42839",
        "juiz_std.geometry.Vector3@sha256:4abcfbbda65f821c0bbc57db2869c4eaf0c37db9629abdafe4b45e16dc2b5e8b",
        "juiz_std.geometry.Quaternion@sha256:19ea592919e93a501b9e97cfa2f785cc063216c1866cc9f9bf68645b39052bd8",
        "juiz_std.geometry.Pose2D@sha256:548bb61771115ffb247d9e2fcb91b294ca88d6794f3eda9091c3301093d3822b",
        "juiz_std.geometry.Pose@sha256:fbbba3a9b972337fd6400bf8e734a0e553c8cf60981d6c6cd8c09c5574c578b6",
        "juiz_std.geometry.Twist2D@sha256:44204c21bc93638e128206f5025c30c6ba3ccc19eb51860615b4e45539e105a3",
        "juiz_std.geometry.Twist@sha256:c3e30253ede4220d30edb2f93352d9fdbbd1de87734d2e6adfde97cc5ab449ab",
        "juiz_std.geometry.Pose2DStamped@sha256:d12b13d35378b5b4e1c58c69d0127163a8a44eced88a9370d3e92a4fe285b2ac",
        "juiz_std.geometry.PoseStamped@sha256:baf659705a5670baebc612b2f6685f8e7eb55778805845519b775682e46a35f3",
        "juiz_std.geometry.Transform@sha256:a866b61bf295cf936bbe1be7972b1409c7a67ffecad8cda77494da54ff854fb0",
        "juiz_std.geometry.TransformStamped@sha256:6e78b3aaccc73862f6ac42082b07a3c84dd6853845160babcbc4fffe322713d9",
        "juiz_std.sensor.ImageInfo@sha256:2d1c807bbde404a420583f01a3914e1ffde48c71dd64ab570139e377b5baa109",
        "juiz_std.sensor.Imu@sha256:462c7a2a736c262fcc206f6cfd599cf83434eff4741f11fce12281a0cb66c61d",
        "juiz_std.sensor.LaserScan@sha256:0a22cd83b68752d02353ecceecc0204c2150155a2947a4d8b5faa08031fbca74",
        "juiz_std.sensor.Range@sha256:579845925f2d9f69e940ef0ba97b1be20f641d9467582f0e4322b8e427ed2fa3",
        "juiz_std.model.ContainerModelInfo@sha256:500282a80f0f81bd0641ae610d73a89d67cdd51ef94801fb2803e4a4a9b8cda1",
    ];
    assert_eq!(actual, expected);
}

/// pyjuiz に同梱する juiz_std (bindings/pyjuiz/juiz_std) が組み込みの JIDL と一致するか (仕様 §24.4)。
/// `JUIZ_IDL_UPDATE_PYTHON_GEN=1 cargo test -p juiz_idl --test idl_test pyjuiz_std_types_are_up_to_date` で作り直す
#[test]
fn pyjuiz_std_types_are_up_to_date() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let inputs: Vec<&str> = juiz_idl::BUILTIN_FILES.iter().map(|(p, _)| *p).collect();
    let model = load_files(&inputs).unwrap();
    let files = generate(&model, &[OutputKind::Python]).unwrap();
    let pyjuiz = root.join("../bindings/pyjuiz");
    if std::env::var_os("JUIZ_IDL_UPDATE_PYTHON_GEN").is_some() {
        let _ = std::fs::remove_dir_all(pyjuiz.join("juiz_std"));
        juiz_idl::write_files(&files, &pyjuiz).unwrap();
    }
    for f in files.iter() {
        assert!(f.path.starts_with("juiz_std"), "{}", f.path.display());
        let path = pyjuiz.join(&f.path);
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            on_disk == f.contents,
            "{} is out of date; regenerate with JUIZ_IDL_UPDATE_PYTHON_GEN=1",
            path.display()
        );
    }
}

/// 書き出し先は `/` 区切りの相対パスを OS の区切りで積んだもの (issue #280)
#[test]
fn generated_file_path_in_uses_os_separator() {
    let f = juiz_idl::GeneratedFile {
        path: "examples/__init__.py".into(),
        contents: String::new(),
    };
    let out = std::path::Path::new("gen");
    let expected = out.join("examples").join("__init__.py");
    assert_eq!(f.path_in(out), expected);
    assert_eq!(
        f.path_in(out).display().to_string(),
        expected.display().to_string()
    );
}

/// float / double の既定値に NaN・無限大 ("NaN"・"Infinity"・"-Infinity") を書ける (#683、datatype.md §4)
#[test]
fn non_finite_float_defaults() {
    let model = load(
        r#"namespace a;
        record R { double far = "Infinity"; float near = "-Infinity"; double unknown = "NaN"; }"#,
    );
    let py = generate(&model, &[OutputKind::Python]).unwrap();
    let py = &py.iter().find(|f| f.path.ends_with("__init__.py")).unwrap().contents;
    assert!(py.contains("far: float = float('inf')"), "{py}");
    assert!(py.contains("near: float = float('-inf')"), "{py}");
    assert!(py.contains("unknown: float = float('nan')"), "{py}");
    let zig = generate(&model, &[OutputKind::Zig]).unwrap();
    let zig: String = zig.iter().map(|f| f.contents.clone()).collect();
    assert!(zig.contains("@import(\"std\").math.inf(f64)"), "{zig}");
    assert!(zig.contains("-@import(\"std\").math.inf(f32)"), "{zig}");
    assert!(zig.contains("@import(\"std\").math.nan(f64)"), "{zig}");
    // ほかの書き方は既定値にできない
    assert!(load_str("namespace a; record R { double x = \"inf\"; }", "test.jidl").is_err());
}

// ---- レコードの union (datatype.md §3.5・§9.2・§11.1、条件付きデータフロー Step 5.1 #700) ----

const NAV: &str = r#"namespace robot.nav;
    record Relocalize { double hint = 0.0; }
    @aliases(["Wait"]) record Hold { string reason; }
    /** 次にすること */
    union Action { null, Relocalize, Hold };
    union Same { null, Hold };
    record Plan {
      union { Hold, Relocalize } next = {"robot.nav.Hold": {"reason": "start"}};
      Action later = null;
      Same same = null;
      array<union { Relocalize, Hold }?> all = [];
    }
    process Action decide(double distance);
    process union { Hold, Relocalize }? again(union { Relocalize, Hold } previous = {"robot.nav.Relocalize": {}});
    container nav { container_process union { Hold, Relocalize, null } peek(); }"#;

#[test]
fn union_declarations_and_names() {
    let model = load(NAV);
    let plan = model.get_type("robot.nav.Plan").unwrap();
    let DataType::Record(r) = plan else { panic!() };
    assert_eq!(
        r.fields[0].data_type.display_name(),
        "union { robot.nav.Hold, robot.nav.Relocalize }"
    );
    assert_eq!(
        r.fields[0].default_as_dict(),
        Some(json!({"robot.nav.Hold": {"reason": "start"}}))
    );
    // union Same { null, Hold }; は T? と同じ
    assert_eq!(
        r.fields[2].data_type,
        DataType::optional(model.get_type("robot.nav.Hold").unwrap().clone())
    );
    // Action? の ? は null を先頭に足す (配列の要素)
    assert_eq!(
        r.fields[3].data_type.display_name(),
        "array<union { null, robot.nav.Relocalize, robot.nav.Hold }>"
    );
    // union は名前付き型ではない (avsc は書かない)
    assert!(model.get_type("robot.nav.Action").is_none());
    // 生成コードの名前: 宣言の名前が優先、名前のないものは最初に出てきた場所から。null の枝は見ない
    let names: Vec<(String, bool)> = model
        .unions
        .iter()
        .map(|u| (u.full_name(), u.declared))
        .collect();
    assert_eq!(
        names,
        [
            ("robot.nav.Action".to_owned(), true),
            ("robot.nav.PlanNext".to_owned(), false),
        ]
    );
    let action = &model.unions[0];
    assert_eq!(action.doc.as_deref(), Some("次にすること"));
    assert!(action.data_type.is_optional_union());
    // シグネチャ: 引数の既定値は最初の枝の型
    let sigs = &model.signatures[0];
    assert_eq!(
        sigs.processes[0].output_schema.name,
        "union { null, robot.nav.Relocalize, robot.nav.Hold }"
    );
    assert_eq!(sigs.processes[1].arguments[0].type_name, "Object");
    assert_eq!(
        sigs.processes[1].arguments[0].default,
        Some(json!({"robot.nav.Relocalize": {}}))
    );
    assert!(load_str(
        &NAV.replace(r#"previous = {"robot.nav.Relocalize": {}}"#, r#"previous = {"robot.nav.Hold": {"reason": "x"}}"#),
        "nav.jidl"
    )
    .unwrap_err()
    .to_string()
    .contains("first branch"));
    // .avsc から読んだ union も場所から名前を付ける
    let dir = temp_dir("union_avsc");
    let avsc = dir.join("plan.avsc");
    let plan_avro = plan.to_avro().unwrap();
    std::fs::write(&avsc, serde_json::to_string(&plan_avro).unwrap()).unwrap();
    let from_avsc = load_files(&[&avsc]).unwrap();
    let names: Vec<String> = from_avsc.unions.iter().map(|u| u.full_name()).collect();
    assert_eq!(names, ["robot.nav.PlanNext", "robot.nav.PlanLater"]);
    assert_eq!(from_avsc.get_type("robot.nav.Plan").unwrap(), plan);
}

#[test]
fn union_generated_code() {
    let model = load(NAV);
    let files = generate(
        &model,
        &[
            OutputKind::Rust,
            OutputKind::RustSkeleton,
            OutputKind::JsonSchema,
            OutputKind::TypeScript,
        ],
    )
    .unwrap();
    let file = |name: &str| {
        files
            .iter()
            .find(|f| f.path.to_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} is not generated"))
            .contents
            .clone()
    };
    let rust = file("robot.nav.rs");
    assert!(
        rust.contains("pub enum Action {\n    Relocalize(Relocalize),\n    Hold(Hold),\n}"),
        "{rust}"
    );
    assert!(rust.contains("pub enum PlanNext {"), "{rust}");
    assert!(rust.contains("pub next: PlanNext,"), "{rust}");
    assert!(rust.contains("pub later: ::std::option::Option<Action>,"), "{rust}");
    assert!(
        rust.contains("pub all: ::std::vec::Vec<::std::option::Option<Action>>,"),
        "{rust}"
    );
    assert!(rust.contains("fn optional_data_type()"), "{rust}");
    let skeleton = file("robot.nav.skeleton.rs");
    assert!(
        skeleton.contains("-> JuizResult<::std::option::Option<crate::robot::nav::Action>>"),
        "{skeleton}"
    );
    assert!(
        skeleton.contains("again(previous: crate::robot::nav::Action) -> JuizResult<::std::option::Option<crate::robot::nav::PlanNext>>"),
        "{skeleton}"
    );
    // JSON Schema は枝ごとに完全名を鍵にしたオブジェクト
    let schema: Value = serde_json::from_str(&file("robot.nav.Plan.schema.json")).unwrap();
    assert_eq!(
        schema["properties"]["later"]["oneOf"],
        json!([
            {"type": "null"},
            {"type": "object", "properties": {"robot.nav.Relocalize": {"$ref": "#/$defs/robot.nav.Relocalize"}},
             "required": ["robot.nav.Relocalize"], "additionalProperties": false},
            {"type": "object", "properties": {"robot.nav.Hold": {"$ref": "#/$defs/robot.nav.Hold"}},
             "required": ["robot.nav.Hold"], "additionalProperties": false},
        ])
    );
    let ts = file("robot.nav.ts");
    assert!(
        ts.contains(r#"next: { "robot.nav.Hold": Hold } | { "robot.nav.Relocalize": Relocalize };"#),
        "{ts}"
    );
    assert!(
        ts.contains(r#"later: null | { "robot.nav.Relocalize": Relocalize } | { "robot.nav.Hold": Hold };"#),
        "{ts}"
    );
    // ほかの言語 (5.3 #702、仕様 §11.1)
    let files = generate(
        &model,
        &[
            OutputKind::Python,
            OutputKind::PythonSkeleton,
            OutputKind::Cpp,
            OutputKind::CppSkeleton,
            OutputKind::Haskell,
            OutputKind::HaskellSkeleton,
            OutputKind::Zig,
            OutputKind::ZigSkeleton,
        ],
    )
    .unwrap();
    let file = |name: &str| {
        files
            .iter()
            .find(|f| f.path.to_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} is not generated"))
            .contents
            .clone()
    };
    let has = |text: &str, parts: &[&str]| {
        for p in parts {
            assert!(text.contains(p), "{p}\n---\n{text}");
        }
    };
    has(
        &file("robot/nav/__init__.py"),
        &[
            "Action = Relocalize | Hold\n",
            "PlanNext = Hold | Relocalize\n",
            "_jt.define_union(",
            r#"("later", "later", _jt.Union(lambda: Action, nullable=True), None)"#,
            "all: list[Action | None]",
            "def peek(self) -> PlanNext | None:",
        ],
    );
    has(
        &file("robot.nav.skeleton.py"),
        &[
            "def decide(distance: float) -> Action | None:",
            r#"def again(previous: Action = {"robot.nav.Relocalize": {}}) -> PlanNext | None:"#,
        ],
    );
    has(
        &file("robot.nav.h"),
        &[
            "#include <variant>",
            "using Action = std::variant<::robot::nav::Relocalize, ::robot::nav::Hold>;",
            "local_type_info<std::optional<::robot::nav::Action>>(",
            r#"if (k == "robot.nav.Hold" || k == "robot.nav.Wait")"#,
            "std::optional<::robot::nav::Action> later{std::nullopt};",
        ],
    );
    has(
        &file("robot.nav.skeleton.cpp"),
        &[
            ".returns<std::optional<::robot::nav::Action>>();\nstd::optional<::robot::nav::Action> decide(double distance)",
            ".add_typed_arg_value<::robot::nav::Action>(\"previous\"",
            "std::optional<::robot::nav::PlanNext> again(const ::robot::nav::Action& previous)",
        ],
    );
    has(
        &file("Robot/Nav.hs"),
        &[
            "data Action\n  = ActionRelocalize Relocalize\n  | ActionHold Hold\n",
            "typeInfoAction = JT.unsafeUnionTypeInfo",
            r#"("robot.nav.Hold", ["robot.nav.Wait"], \v -> ActionHold <$> JC.fromValue v)"#,
            r#"ActionHold v -> JT.unionValue "robot.nav.Hold" (JC.toValue v)"#,
        ],
    );
    has(
        &file("RobotNavComponent.hs"),
        &[
            "decide_process :: Double -> Maybe Robot.Nav.Action",
            "again_process :: Robot.Nav.Action -> Maybe Robot.Nav.PlanNext",
            "addTypedArgValue (Proxy :: Proxy Robot.Nav.Action) \"previous\"",
        ],
    );
    has(
        &file("robot/nav.zig"),
        &[
            "pub const Action = union(enum) {\n    relocalize: Relocalize,\n    hold: Hold,\n",
            ".optional_avro = ",
        ],
    );
    has(
        &file("robot_nav_component.zig"),
        &[
            "fn decide(args: struct { distance: f64 }) !?types.robot.nav.Action {",
            "previous: types.robot.nav.Action = .{ .relocalize = .{} }",
        ],
    );
    // null を含む union の引数は C++ と Zig では書けない (T? と同じ)
    let nullable_arg = load(&NAV.replace(
        r#"union { Relocalize, Hold } previous = {"robot.nav.Relocalize": {}}"#,
        "Action previous = null",
    ));
    for kind in [OutputKind::CppSkeleton, OutputKind::ZigSkeleton] {
        assert!(generate(&nullable_arg, &[kind]).is_err(), "{kind:?}");
    }
    // ROS 2 には書き出せない
    let e = juiz_idl::ros2::export_ros2(
        model.get_type("robot.nav.Plan").unwrap(),
        &Default::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("no ROS 2 type"), "{e}");
}

#[test]
fn union_jidl_round_trip() {
    let model = load(NAV);
    let plan = model.get_type("robot.nav.Plan").unwrap();
    let text = juiz_idl::to_jidl(plan);
    assert!(
        text.contains("  union { null, Relocalize, Hold } later = null;\n"),
        "{text}"
    );
    let again = load(&text);
    assert_eq!(again.get_type("robot.nav.Plan").unwrap(), plan, "{text}");
}
