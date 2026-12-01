//! Composite の match ノード (docs/spec/composition.md §3.5、条件付きデータフロー Step 6.1 #720)
//!
//! - `on` の値 (レコードの union) の枝ごとに、選んだ `then` だけを評価する。`as` の中身は `ref` で渡す
//! - 当てはまらない枝は null。結果の型は `T?` になり、外側の接続では値なしになる
//! - 型の検査 (`on`・`case`・`as`・`ref`・結果の型・`const`) は定義時の `CompositeManifestInvalidError`
//! - 型と違う `on` の値は、match の位置の `CompositeNodeError`
//!
//! プラグインは使わず、型付きの manifest の Factory をテストの中で登録する (datatype/union_case.rs と同じ)。
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use juiz_core::prelude::*;
use juiz_sdk::connections::ConnectionManifest;
use juiz_sdk::manifests::{
    CompositeArgument, CompositeCase, CompositeManifest, CompositeMatch, CompositeNode,
    CompositeRoot, ExposeSpec,
};
use juiz_sdk::processes::ProcessBodyFunctionType;
use juiz_sdk::types::{DataType, RecordField, RecordType, TypeSchema};

const HOLD: &str = "t.nav.Hold";
const RELOCALIZE: &str = "t.nav.Relocalize";

fn hold() -> DataType {
    DataType::Record(
        RecordType::new("t.nav", "Hold").field(RecordField::new("reason", DataType::String)),
    )
}

fn relocalize() -> DataType {
    DataType::Record(
        RecordType::new("t.nav", "Relocalize").field(RecordField::new("hint", DataType::Double)),
    )
}

fn pose() -> DataType {
    DataType::Record(
        RecordType::new("t.nav", "Pose").field(RecordField::new("x", DataType::Double)),
    )
}

fn action() -> DataType {
    DataType::record_union(vec![relocalize(), hold()]).unwrap()
}

fn schema(t: DataType) -> TypeSchema {
    TypeSchema::from_data_type(&t).unwrap()
}

/// 引数 which が "hold" なら Hold、"reloc" なら Relocalize、"bad" なら union に無い枝、"raw" なら包んでいない値、ほかは null
fn decide(args: CapsuleMap) -> JuizResult<Capsule> {
    let which = args
        .get("which")?
        .lock_as_value(|v| v.as_str().map(|s| s.to_owned()))?;
    Ok(match which.as_deref() {
        Some("hold") => jvalue!({"t.nav.Hold": {"reason": "busy"}}).into(),
        Some("reloc") => jvalue!({"t.nav.Relocalize": {"hint": 1.5}}).into(),
        Some("bad") => jvalue!({"t.nav.Other": {}}).into(),
        Some("raw") => jvalue!(42).into(),
        _ => Value::Null.into(),
    })
}

static RELOCALIZE_CALLS: AtomicUsize = AtomicUsize::new(0);
static HOLD_CALLS: AtomicUsize = AtomicUsize::new(0);

/// relocalize(r: Relocalize) -> Pose。x は hint
fn relocalize_fn(args: CapsuleMap) -> JuizResult<Capsule> {
    RELOCALIZE_CALLS.fetch_add(1, Ordering::SeqCst);
    let hint = args
        .get("r")?
        .lock_as_value(|v| v.get("hint").cloned().unwrap_or(Value::Null))?;
    Ok(jvalue!({ "x": hint }).into())
}

/// hold_pose(h: Hold) -> Pose。x は -1
fn hold_pose(args: CapsuleMap) -> JuizResult<Capsule> {
    HOLD_CALLS.fetch_add(1, Ordering::SeqCst);
    let _ = args.get("h")?;
    Ok(jvalue!({ "x": -1.0 }).into())
}

/// scaled(r: Relocalize, gain: double) -> Pose
fn scaled(args: CapsuleMap) -> JuizResult<Capsule> {
    let hint = args
        .get("r")?
        .lock_as_value(|v| v.get("hint").and_then(|h| h.as_f64()).unwrap_or(0.0))?;
    let gain = args
        .get("gain")?
        .lock_as_value(|v| v.as_f64().unwrap_or(0.0))?;
    Ok(jvalue!({ "x": hint * gain }).into())
}

fn zero_pose(_: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!({ "x": 0.0 }).into())
}

fn make_long(_: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!(7).into())
}

fn echo(args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(args.get("v")?.lock_as_value(|v| v.clone())?.into())
}

fn echo_opt(args: CapsuleMap) -> JuizResult<Capsule> {
    let v = args.get("v")?.lock_as_value(|v| v.clone())?;
    Ok(jvalue!({ "got": v }).into())
}

fn manifests() -> JuizResult<Vec<(ProcessManifest, ProcessBodyFunctionType)>> {
    Ok(vec![
        (
            ProcessManifest::new("decide")
                .add_object_arg("which", "", jvalue!("hold"))
                .set_output_schema(Some(schema(DataType::optional(action()))))?,
            decide,
        ),
        (
            ProcessManifest::new("decide_strict")
                .add_object_arg("which", "", jvalue!("hold"))
                .set_output_schema(Some(schema(action())))?,
            decide,
        ),
        (
            ProcessManifest::new("decide_untyped").add_object_arg("which", "", jvalue!("hold")),
            decide,
        ),
        (
            ProcessManifest::new("relocalize")
                .add_typed_arg("r", "", schema(relocalize()), Value::Null)?
                .set_output_schema(Some(schema(pose())))?,
            relocalize_fn,
        ),
        (
            ProcessManifest::new("relocalize_untyped").add_typed_arg(
                "r",
                "",
                schema(relocalize()),
                Value::Null,
            )?,
            relocalize_fn,
        ),
        (
            ProcessManifest::new("hold_pose")
                .add_typed_arg("h", "", schema(hold()), Value::Null)?
                .set_output_schema(Some(schema(pose())))?,
            hold_pose,
        ),
        (
            ProcessManifest::new("scaled")
                .add_typed_arg("r", "", schema(relocalize()), Value::Null)?
                .add_typed_arg("gain", "", schema(DataType::Double), jvalue!(2.0))?
                .set_output_schema(Some(schema(pose())))?,
            scaled,
        ),
        (
            ProcessManifest::new("zero_pose").set_output_schema(Some(schema(pose())))?,
            zero_pose,
        ),
        (
            ProcessManifest::new("zero_pose_opt")
                .set_output_schema(Some(schema(DataType::optional(pose()))))?,
            zero_pose,
        ),
        (
            ProcessManifest::new("make_long").set_output_schema(Some(schema(DataType::Long)))?,
            make_long,
        ),
        (
            ProcessManifest::new("read_pose")
                .use_memo(true)
                .add_typed_arg("v", "", schema(pose()), Value::Null)?,
            echo,
        ),
        (
            ProcessManifest::new("read_pose_opt").add_typed_arg(
                "v",
                "",
                schema(DataType::optional(pose())),
                Value::Null,
            )?,
            echo_opt,
        ),
        (
            ProcessManifest::new("read_hold").add_typed_arg(
                "v",
                "",
                schema(hold()),
                Value::Null,
            )?,
            echo,
        ),
    ])
}

struct Factories(HashMap<String, ProcessFactoryPtr>);

impl Factories {
    fn new() -> JuizResult<Self> {
        let mut map = HashMap::new();
        for (manifest, function) in manifests()? {
            map.insert(
                manifest.type_name.clone(),
                process_factory_create(manifest, function)?,
            );
        }
        Ok(Factories(map))
    }

    fn composite(&mut self, composite: &CompositeManifest) -> JuizResult<ProcessFactoryPtr> {
        let pf = composite_process_factory_create(composite, |name| self.0.get(name).cloned())?;
        self.0.insert(composite.type_name.clone(), pf.clone());
        Ok(pf)
    }
}

fn node(process: &str) -> CompositeNode {
    CompositeNode::new(process)
}

fn then_node(n: CompositeNode) -> CompositeArgument {
    CompositeArgument::Node(Box::new(n))
}

fn then_const(v: Value) -> CompositeArgument {
    CompositeArgument::Const(v)
}

/// 仕様 §3.5 の例: Relocalize なら relocalize(r)、Hold なら null、null の枝は書かない
fn patrol() -> CompositeMatch {
    CompositeMatch::new(node("decide"))
        .case(
            CompositeCase::new(RELOCALIZE, then_node(node("relocalize").arg_ref("r", "r")))
                .as_name("r"),
        )
        .case(CompositeCase::new(HOLD, then_const(Value::Null)))
}

fn call(pf: &ProcessFactoryPtr, which: &str) -> JuizResult<Value> {
    let p = pf
        .lock()?
        .create_process(&ProcessManifest::new(pf.type_name()).name("p0"))?;
    let mut args = CapsuleMap::new();
    args.insert("which".to_owned(), jvalue!(which).into());
    let v = p.lock()?.call(args)?.lock_as_value(|v| v.clone())?;
    Ok(v)
}

/// 定義時エラーの位置とメッセージ
fn invalid_error(r: JuizResult<ProcessFactoryPtr>) -> (String, String) {
    let e = match r {
        Ok(_) => panic!("must fail"),
        Err(e) => e,
    };
    match e.downcast_ref::<JuizError>() {
        Some(JuizError::CompositeManifestInvalidError { path, message, .. }) => {
            (path.clone(), message.clone())
        }
        other => panic!("unexpected error: {other:?} ({e:#})"),
    }
}

#[test]
fn root_match_selects_branch_and_passes_ref() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let pf = f.composite(&CompositeManifest::new("patrol", patrol()))?;
    let m = pf.lock()?.manifest()?;
    // 書いていない null の枝と const: null があるので Pose?
    assert_eq!(m.output_schema, Some(schema(DataType::optional(pose()))));
    assert!(m.outputs.is_none(), "根が match なら outputs は付けない");
    let names: Vec<&str> = m.arguments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["which"]);
    // profile には書いたとおりの形で出る (書かなかった as・default は出さない)
    let body = serde_json::to_value(&m.composition.as_ref().unwrap().body)?;
    assert_eq!(
        body,
        jvalue!({"match": {
            "on": {"process": "decide", "args": {"which": {"expose": "which"}}},
            "cases": [
                {"case": RELOCALIZE, "as": "r", "then": {"process": "relocalize", "args": {"r": {"ref": "r"}}}},
                {"case": HOLD, "then": {"const": null}},
            ]
        }})
    );

    assert_eq!(call(&pf, "reloc")?, jvalue!({"x": 1.5}));
    assert_eq!(call(&pf, "hold")?, Value::Null);
    assert_eq!(call(&pf, "none")?, Value::Null, "当てはまらない枝は null");
    Ok(())
}

#[test]
fn only_selected_branch_is_evaluated() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let pf = f.composite(&CompositeManifest::new(
        "only_selected",
        CompositeMatch::new(node("decide_strict"))
            .case(
                CompositeCase::new(RELOCALIZE, then_node(node("relocalize").arg_ref("r", "r")))
                    .as_name("r"),
            )
            .case(
                CompositeCase::new(HOLD, then_node(node("hold_pose").arg_ref("h", "h")))
                    .as_name("h"),
            ),
    ))?;
    // 全部の枝を書いたので省略可能にならない
    assert_eq!(pf.lock()?.manifest()?.output_schema, Some(schema(pose())));
    let (r0, h0) = (
        RELOCALIZE_CALLS.load(Ordering::SeqCst),
        HOLD_CALLS.load(Ordering::SeqCst),
    );
    assert_eq!(call(&pf, "hold")?, jvalue!({"x": -1.0}));
    // ほかのテストも並行して relocalize を呼ぶので、hold_pose の回数だけを厳密に見る
    assert_eq!(HOLD_CALLS.load(Ordering::SeqCst), h0 + 1);
    assert_eq!(call(&pf, "reloc")?, jvalue!({"x": 1.5}));
    assert_eq!(
        HOLD_CALLS.load(Ordering::SeqCst),
        h0 + 1,
        "選ばなかった枝の子は呼ばない"
    );
    assert!(RELOCALIZE_CALLS.load(Ordering::SeqCst) > r0);
    Ok(())
}

#[test]
fn default_covers_other_branches_and_null() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let pf = f.composite(&CompositeManifest::new(
        "with_default",
        CompositeMatch::new(node("decide"))
            .case(
                CompositeCase::new(RELOCALIZE, then_node(node("relocalize").arg_ref("r", "r")))
                    .as_name("r"),
            )
            .default(then_node(node("zero_pose"))),
    ))?;
    assert_eq!(pf.lock()?.manifest()?.output_schema, Some(schema(pose())));
    assert_eq!(call(&pf, "reloc")?, jvalue!({"x": 1.5}));
    assert_eq!(call(&pf, "hold")?, jvalue!({"x": 0.0}));
    assert_eq!(call(&pf, "none")?, jvalue!({"x": 0.0}), "null も default");
    Ok(())
}

#[test]
fn case_null_and_optional_then() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let pf = f.composite(&CompositeManifest::new(
        "null_case",
        CompositeMatch::new(node("decide"))
            .case(CompositeCase::null(then_node(node("zero_pose"))))
            .case(CompositeCase::new(HOLD, then_node(node("zero_pose_opt")))),
    ))?;
    // then が Pose? なので結果も Pose?
    assert_eq!(
        pf.lock()?.manifest()?.output_schema,
        Some(schema(DataType::optional(pose())))
    );
    assert_eq!(call(&pf, "none")?, jvalue!({"x": 0.0}));
    assert_eq!(call(&pf, "reloc")?, Value::Null);
    Ok(())
}

#[test]
fn match_as_argument_is_type_checked() -> JuizResult<()> {
    let mut f = Factories::new()?;
    // 結果が Pose? の match は Pose? の引数に渡せる
    let pf = f.composite(&CompositeManifest::new(
        "into_optional",
        node("read_pose_opt").arg_match("v", patrol()),
    ))?;
    assert_eq!(call(&pf, "reloc")?, jvalue!({"got": {"x": 1.5}}));
    assert_eq!(call(&pf, "none")?, jvalue!({"got": null}));

    // Pose (省略不可) の引数には渡せない (Composite の中では値なしの規則を使わない)
    let (path, message) = invalid_error(f.composite(&CompositeManifest::new(
        "into_strict",
        node("read_pose").arg_match("v", patrol()),
    )));
    assert_eq!(path, "body.v");
    assert!(message.contains("result of match"), "{message}");

    // ref のレコードは受ける引数と比べる
    let (path, _) = invalid_error(
        f.composite(&CompositeManifest::new(
            "ref_mismatch",
            CompositeMatch::new(node("decide")).case(
                CompositeCase::new(RELOCALIZE, then_node(node("read_hold").arg_ref("v", "r")))
                    .as_name("r"),
            ),
        )),
    );
    assert_eq!(path, format!("body[{RELOCALIZE}].v"));
    Ok(())
}

#[test]
fn nested_match_sees_outer_name() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let inner = CompositeMatch::new(node("decide").arg_expose("which", ExposeSpec::new("which2")))
        .case(CompositeCase::new(
            HOLD,
            then_node(node("relocalize").arg_ref("r", "r")),
        ))
        .default(then_node(node("zero_pose")));
    let pf = f.composite(&CompositeManifest::new(
        "nested",
        CompositeMatch::new(node("decide"))
            .case(
                CompositeCase::new(RELOCALIZE, CompositeArgument::Match(Box::new(inner)))
                    .as_name("r"),
            )
            .default(then_node(node("zero_pose"))),
    ))?;
    let m = pf.lock()?.manifest()?;
    assert_eq!(m.output_schema, Some(schema(pose())));
    let names: Vec<&str> = m.arguments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["which", "which2"]);
    let p = pf
        .lock()?
        .create_process(&ProcessManifest::new("nested").name("n0"))?;
    let mut args = CapsuleMap::new();
    args.insert("which".to_owned(), jvalue!("reloc").into());
    args.insert("which2".to_owned(), jvalue!("hold").into());
    let v = p.lock()?.call(args)?.lock_as_value(|v| v.clone())?;
    assert_eq!(v, jvalue!({"x": 1.5}), "外側の r が内側で見える");

    // 内側で同じ名前を付けたらエラー (隠さない)
    let shadow = CompositeMatch::new(node("decide"))
        .case(CompositeCase::new(RELOCALIZE, then_node(node("zero_pose"))).as_name("r"));
    let (path, message) = invalid_error(f.composite(&CompositeManifest::new(
        "shadow",
        CompositeMatch::new(node("decide")).case(
            CompositeCase::new(RELOCALIZE, CompositeArgument::Match(Box::new(shadow))).as_name("r"),
        ),
    )));
    assert_eq!(path, format!("body[{RELOCALIZE}][{RELOCALIZE}]"));
    assert!(message.contains("already used"), "{message}");
    Ok(())
}

#[test]
fn arguments_are_collected_from_all_branches() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let pf = f.composite(&CompositeManifest::new(
        "collect",
        CompositeMatch::new(node("decide"))
            .case(
                CompositeCase::new(RELOCALIZE, then_node(node("scaled").arg_ref("r", "r")))
                    .as_name("r"),
            )
            .default(then_node(node("zero_pose"))),
    ))?;
    let m = pf.lock()?.manifest()?;
    let names: Vec<&str> = m.arguments.iter().map(|a| a.name.as_str()).collect();
    // on、cases の順。ref は公開しない
    assert_eq!(names, vec!["which", "gain"]);
    let p = pf
        .lock()?
        .create_process(&ProcessManifest::new("collect").name("c0"))?;
    let mut args = CapsuleMap::new();
    args.insert("which".to_owned(), jvalue!("reloc").into());
    args.insert("gain".to_owned(), jvalue!(3.0).into());
    assert_eq!(
        p.lock()?.call(args)?.lock_as_value(|v| v.clone())?,
        jvalue!({"x": 4.5})
    );
    Ok(())
}

#[test]
fn definition_errors_have_match_positions() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let mut expect = |name: &str, m: CompositeMatch, want_path: &str, want: &str| {
        let (path, message) = invalid_error(f.composite(&CompositeManifest::new(name, m)));
        assert_eq!(path, want_path, "{name}: {message}");
        assert!(message.contains(want), "{name}: {message}");
    };
    let reloc_then = || then_node(node("zero_pose"));

    expect(
        "untyped_on",
        CompositeMatch::new(node("decide_untyped"))
            .case(CompositeCase::new(RELOCALIZE, reloc_then())),
        "body.on",
        "no output type",
    );
    expect(
        "record_on",
        CompositeMatch::new(node("zero_pose")).case(CompositeCase::new(RELOCALIZE, reloc_then())),
        "body.on",
        "union of records",
    );
    expect(
        "unknown_case",
        CompositeMatch::new(node("decide")).case(CompositeCase::new("t.nav.Other", reloc_then())),
        "body[t.nav.Other]",
        "not a branch",
    );
    expect(
        "null_on_strict",
        CompositeMatch::new(node("decide_strict")).case(CompositeCase::null(reloc_then())),
        "body[null]",
        "not optional",
    );
    expect(
        "twice",
        CompositeMatch::new(node("decide"))
            .case(CompositeCase::new(HOLD, reloc_then()))
            .case(CompositeCase::new(HOLD, reloc_then())),
        &format!("body[{HOLD}]"),
        "twice",
    );
    expect(
        "useless_default",
        CompositeMatch::new(node("decide_strict"))
            .case(CompositeCase::new(HOLD, reloc_then()))
            .case(CompositeCase::new(RELOCALIZE, reloc_then()))
            .default(reloc_then()),
        "body[default]",
        "never used",
    );
    expect(
        "as_on_null",
        CompositeMatch::new(node("decide")).case(CompositeCase::null(reloc_then()).as_name("n")),
        "body[null]",
        "case null",
    );
    expect(
        "ref_in_default",
        CompositeMatch::new(node("decide"))
            .case(CompositeCase::new(RELOCALIZE, reloc_then()).as_name("r"))
            .default(then_node(node("relocalize").arg_ref("r", "r"))),
        "body[default].r",
        "not visible",
    );
    expect(
        "then_expose",
        CompositeMatch::new(node("decide")).case(CompositeCase::new(
            HOLD,
            CompositeArgument::Expose(ExposeSpec::new("x")),
        )),
        &format!("body[{HOLD}]"),
        "expose",
    );
    expect(
        "different_types",
        CompositeMatch::new(node("decide"))
            .case(CompositeCase::new(HOLD, reloc_then()))
            .case(CompositeCase::new(RELOCALIZE, then_node(node("make_long")))),
        "body",
        "different types",
    );
    expect(
        "const_mismatch",
        CompositeMatch::new(node("decide"))
            .case(CompositeCase::new(HOLD, reloc_then()))
            .case(CompositeCase::new(RELOCALIZE, then_const(jvalue!("far")))),
        &format!("body[{RELOCALIZE}]"),
        "does not match",
    );
    expect(
        "empty_cases",
        CompositeMatch::new(node("decide")),
        "body",
        "must not be empty",
    );
    Ok(())
}

#[test]
fn untyped_branch_makes_result_untyped() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let pf = f.composite(&CompositeManifest::new(
        "untyped_result",
        CompositeMatch::new(node("decide"))
            .case(
                CompositeCase::new(
                    RELOCALIZE,
                    then_node(node("relocalize_untyped").arg_ref("r", "r")),
                )
                .as_name("r"),
            )
            .case(CompositeCase::new(HOLD, then_node(node("make_long")))),
    ))?;
    assert_eq!(pf.lock()?.manifest()?.output_schema, None);
    // const だけでも型なし
    let pf = f.composite(&CompositeManifest::new(
        "const_only",
        CompositeMatch::new(node("decide"))
            .case(CompositeCase::new(RELOCALIZE, then_const(jvalue!(1))))
            .case(CompositeCase::new(HOLD, then_const(jvalue!("two")))),
    ))?;
    assert_eq!(pf.lock()?.manifest()?.output_schema, None);
    assert_eq!(call(&pf, "hold")?, jvalue!("two"));
    Ok(())
}

#[test]
fn value_not_in_union_is_error_at_match() -> JuizResult<()> {
    let mut f = Factories::new()?;
    let pf = f.composite(&CompositeManifest::new(
        "outer",
        node("read_pose_opt").arg_match("v", patrol()),
    ))?;
    for which in ["bad", "raw"] {
        let e = call(&pf, which).expect_err("must fail");
        match e.downcast_ref::<JuizError>() {
            Some(JuizError::CompositeNodeError {
                path,
                child_type_name,
                ..
            }) => {
                assert_eq!(path, "body.v");
                assert_eq!(child_type_name, "match");
            }
            other => panic!("CompositeNodeError ではない: {other:?} ({e:#})"),
        }
    }
    Ok(())
}

/// conf・API と同じ形 (JSON) の定義が通り、Composite の null は外側の接続で値なしになる
#[test]
fn null_result_is_none_for_outer_connection() -> JuizResult<()> {
    crate::common::logger::init();
    System::new(jvalue!({
        "name": "match_outer",
        "option": { "http_broker": { "start": false } },
    }))?
    .setup()?
    .run_and_do_once(|system| {
        let composite: CompositeManifest = serde_json::from_value(jvalue!({
            "type_name": "patrol_relocalize",
            "body": {
                "match": {
                    "on": { "process": "decide" },
                    "cases": [
                        { "case": RELOCALIZE, "as": "r", "then": { "process": "relocalize", "args": { "r": { "ref": "r" } } } },
                        { "case": HOLD, "then": { "const": null } }
                    ]
                }
            }
        }))?;
        assert!(matches!(composite.body, CompositeRoot::Match(_)));
        {
            let mut cb = system.core_broker().lock_mut()?;
            for (manifest, function) in manifests()? {
                let type_name = manifest.type_name.clone();
                cb.worker_mut()
                    .store_mut()
                    .processes
                    .register_factory(&type_name, process_factory_create(manifest, function)?)?;
            }
            cb.worker_mut().register_composite(&composite)?;
        }
        let create = |type_name: &str, name: &str| -> JuizResult<ProcessPtr> {
            system
                .core_broker()
                .lock_mut()?
                .worker_mut()
                .create_process_ref(&ProcessManifest::new(type_name).name(name))
        };
        let pr = create("patrol_relocalize", "pr0")?;
        let rp = create("read_pose", "rp0")?;
        let manifest = ConnectionManifest::new(
            ConnectionType::Push,
            pr.identifier(),
            "v".to_owned(),
            rp.identifier(),
        );
        system.core_broker().lock_mut()?.connection_create(&manifest)?;
        let output_of = |p: &ProcessPtr| -> JuizResult<Value> {
            let out = p.lock()?.get_output();
            if out.is_null() || !out.is_value()? {
                return Ok(Value::Null);
            }
            out.lock_as_value(|v| v.clone())
        };

        pr.lock_mut()?.p_apply("which", jvalue!("reloc").into())?;
        pr.lock()?.execute()?;
        assert_eq!(output_of(&rp)?, jvalue!({"x": 1.5}));

        pr.lock_mut()?.p_apply("which", jvalue!("hold").into())?;
        assert!(pr.lock()?.execute()?.is_none_marked(), "Pose? の null は値なし");
        assert!(pr.lock()?.profile()?.last_output_none);
        assert_eq!(output_of(&rp)?, jvalue!({"x": 1.5}), "下流は動かない");
        Ok(())
    })
}
