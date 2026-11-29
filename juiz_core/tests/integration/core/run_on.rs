//! `run_on: updated` (docs/spec/conditional-dataflow.md §5、issue #647)
//!
//! `run_on: updated` の Process は、EC からの execute では新しい入力がある周期だけ本体を動かす。
//! push_by・invoke・call は `run_on` に関係なく今のとおり

use juiz_core::prelude::*;
use juiz_sdk::types::{DataType, TypeSchema};
use std::cell::Cell;

// 本体は呼んだスレッドで同期に動くので、呼ばれた回数はスレッドごとに数える
thread_local! {
    static BODY_CALLS: Cell<usize> = const { Cell::new(0) };
    static SINK_CALLS: Cell<usize> = const { Cell::new(0) };
}

fn body_calls() -> usize {
    BODY_CALLS.with(|c| c.get())
}

fn sink_calls() -> usize {
    SINK_CALLS.with(|c| c.get())
}

fn long() -> TypeSchema {
    TypeSchema::from_data_type(&DataType::Long).unwrap()
}

fn optional_long() -> TypeSchema {
    TypeSchema::from_data_type(&DataType::optional(DataType::Long)).unwrap()
}

fn i64_arg(args: &CapsuleMap, name: &str) -> JuizResult<i64> {
    args.get(name)?
        .lock_as_value(|v| v.as_i64())?
        .ok_or_else(|| juiz_sdk::anyhow::anyhow!("{name} is not an integer"))
}

/// a + b (呼ばれた回数を数える)
fn add_function(args: CapsuleMap) -> JuizResult<Capsule> {
    BODY_CALLS.with(|c| c.set(c.get() + 1));
    Ok(jvalue!(i64_arg(&args, "a")? + i64_arg(&args, "b")?).into())
}

/// v をそのまま返す (下流で push が届いたかを数える)
fn sink_function(args: CapsuleMap) -> JuizResult<Capsule> {
    SINK_CALLS.with(|c| c.set(c.get() + 1));
    Ok(jvalue!(i64_arg(&args, "v")?).into())
}

/// x * 10
fn ten_function(args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!(i64_arg(&args, "x")? * 10).into())
}

/// x が負なら null (値なし)、それ以外は x * 10
fn maybe_function(args: CapsuleMap) -> JuizResult<Capsule> {
    let x = i64_arg(&args, "x")?;
    if x < 0 {
        return Ok(Value::Null.into());
    }
    Ok(jvalue!(x * 10).into())
}

/// (a: long, b: long) -> long。run_on を指定する
fn new_add(name: &str, run_on: Option<RunOn>) -> JuizResult<ProcessPtr> {
    let mut m = ProcessManifest::new("add")
        .name(name)
        .use_memo(true)
        .add_typed_arg("a", "input", long(), jvalue!(1))?
        .add_typed_arg("b", "input", long(), jvalue!(2))?
        .set_output_schema(Some(long()))?;
    if let Some(r) = run_on {
        m = m.run_on(r);
    }
    Ok(ProcessPtr::new(process_new(m, add_function)?))
}

fn new_sink(name: &str) -> JuizResult<ProcessPtr> {
    let m = ProcessManifest::new("sink")
        .name(name)
        .use_memo(true)
        .add_typed_arg("v", "input", long(), jvalue!(0))?
        .set_output_schema(Some(long()))?;
    Ok(ProcessPtr::new(process_new(m, sink_function)?))
}

/// (x: long) -> long
fn new_ten(name: &str) -> JuizResult<ProcessPtr> {
    let m = ProcessManifest::new("ten")
        .name(name)
        .use_memo(true)
        .add_typed_arg("x", "input", long(), jvalue!(1))?
        .set_output_schema(Some(long()))?;
    Ok(ProcessPtr::new(process_new(m, ten_function)?))
}

/// (x: long) -> long?
fn new_maybe(name: &str) -> JuizResult<ProcessPtr> {
    let m = ProcessManifest::new("maybe")
        .name(name)
        .use_memo(true)
        .add_typed_arg("x", "input", long(), jvalue!(1))?
        .set_output_schema(Some(optional_long()))?;
    Ok(ProcessPtr::new(process_new(m, maybe_function)?))
}

fn link(src: &ProcessPtr, dst: &ProcessPtr, arg: &str, t: ConnectionType) -> JuizResult<()> {
    connect(
        src.clone(),
        dst.clone(),
        &ConnectionManifest::new(t, src.identifier(), arg.to_owned(), dst.identifier()),
    )?;
    Ok(())
}

fn apply(p: &ProcessPtr, arg: &str, v: i64) -> JuizResult<()> {
    p.lock_mut()?.p_apply(arg, jvalue!(v).into())?;
    Ok(())
}

fn execute(p: &ProcessPtr) -> JuizResult<CapsulePtr> {
    p.lock()?.execute()
}

fn int_of(c: CapsulePtr) -> i64 {
    c.lock_as_value(|v| v.as_i64().expect("not an integer"))
        .unwrap()
}

fn output_of(p: &ProcessPtr) -> JuizResult<Option<i64>> {
    let out = p.lock()?.get_output();
    if out.is_empty()? {
        return Ok(None);
    }
    Ok(Some(out.lock_as_value(|v| v.as_i64().unwrap())?))
}

// ---- 新しい入力がない周期 (§5.2・§5.3) ----

/// 一度も値が届いていなければ、memo が空でも動かない。本体を呼ばず、push もしない
#[test]
fn no_input_does_nothing() -> JuizResult<()> {
    let p = new_add("add0", Some(RunOn::Updated))?;
    let s = new_sink("sink0")?;
    link(&p, &s, "v", ConnectionType::Push)?;
    for _ in 0..3 {
        let out = execute(&p)?;
        assert!(out.is_none_marked());
    }
    assert_eq!(body_calls(), 0);
    assert_eq!(sink_calls(), 0);
    assert_eq!(output_of(&p)?, None);
    assert!(!p.lock()?.profile()?.last_output_none);
    Ok(())
}

/// p_apply で届いた周期だけ動き、次の周期は何もしない (memo を送り直さない)
#[test]
fn runs_only_when_p_apply_arrives() -> JuizResult<()> {
    let p = new_add("add0", Some(RunOn::Updated))?;
    let s = new_sink("sink0")?;
    link(&p, &s, "v", ConnectionType::Push)?;

    apply(&p, "a", 10)?;
    assert_eq!(int_of(execute(&p)?), 12);
    assert_eq!((body_calls(), sink_calls()), (1, 1));

    assert!(execute(&p)?.is_none_marked());
    assert!(execute(&p)?.is_none_marked());
    assert_eq!((body_calls(), sink_calls()), (1, 1));
    // memo は前の値のまま、値なしの印も立たない
    assert_eq!(output_of(&p)?, Some(12));
    assert!(!p.lock()?.profile()?.last_output_none);

    apply(&p, "b", 5)?;
    assert_eq!(int_of(execute(&p)?), 15);
    assert_eq!((body_calls(), sink_calls()), (2, 2));
    Ok(())
}

/// apply 接続で届いた周期だけ動く
#[test]
fn runs_only_when_apply_connection_arrives() -> JuizResult<()> {
    let src = new_ten("ten0")?;
    let p = new_add("add0", Some(RunOn::Updated))?;
    link(&src, &p, "a", ConnectionType::Apply)?;

    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 0);

    execute(&src)?; // a = 10 が届く
    assert_eq!(int_of(execute(&p)?), 12);
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 1);

    apply(&src, "x", 3)?;
    execute(&src)?; // a = 30
    assert_eq!(int_of(execute(&p)?), 32);
    assert_eq!(body_calls(), 2);
    Ok(())
}

/// Pull の上流が updated の周期だけ動く。上流が変わらなければ何もしない
#[test]
fn runs_only_when_pull_source_is_updated() -> JuizResult<()> {
    let src = new_ten("ten0")?;
    let p = new_add("add0", Some(RunOn::Updated))?;
    link(&src, &p, "a", ConnectionType::Pull)?;

    // 上流の memo が空なので上流は updated。pull して動く
    assert_eq!(int_of(execute(&p)?), 12);
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 1);

    apply(&src, "x", 4)?;
    assert_eq!(int_of(execute(&p)?), 42);
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 2);
    Ok(())
}

/// push で届いた値は「新しい入力」に数えない。push はそれ自体が実行なので、その時に動く
#[test]
fn push_runs_regardless_of_run_on() -> JuizResult<()> {
    let src = new_ten("ten0")?;
    let p = new_add("add0", Some(RunOn::Updated))?;
    link(&src, &p, "a", ConnectionType::Push)?;

    execute(&src)?; // push_by で a = 10 のまま add0 が動く
    assert_eq!(body_calls(), 1);
    assert_eq!(output_of(&p)?, Some(12));
    // 届いた値でもう動いたので、EC の周期では動かない
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 1);
    Ok(())
}

/// invoke・call・call_partial は run_on に関係なく今のとおり
#[test]
fn invoke_and_call_ignore_run_on() -> JuizResult<()> {
    let p = new_add("add0", Some(RunOn::Updated))?;
    // memo が空なので invoke は本体を呼ぶ
    assert_eq!(int_of(p.lock()?.invoke()?), 3);
    assert_eq!(body_calls(), 1);
    // memo があれば memo を返す (本体は呼ばない)
    assert_eq!(int_of(p.lock()?.invoke()?), 3);
    assert_eq!(body_calls(), 1);

    let args: CapsuleMap = vec![
        ("a".to_owned(), CapsulePtr::from(jvalue!(5))),
        ("b".to_owned(), CapsulePtr::from(jvalue!(6))),
    ]
    .into();
    assert_eq!(int_of(p.lock()?.call(args)?), 11);
    let args: CapsuleMap = vec![("a".to_owned(), CapsulePtr::from(jvalue!(7)))].into();
    assert_eq!(int_of(p.lock()?.call_partial(args)?), 9);
    assert_eq!(body_calls(), 3);

    // EC の周期では、新しい入力が無いので動かない
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 3);
    Ok(())
}

/// 既定 (always) と明示の always は今のまま、毎周期動く (memo があれば本体は呼ばないが、push は送る)
#[test]
fn always_is_unchanged() -> JuizResult<()> {
    for run_on in [None, Some(RunOn::Always)] {
        let before = (body_calls(), sink_calls());
        let p = new_add("add0", run_on)?;
        let s = new_sink("sink0")?;
        link(&p, &s, "v", ConnectionType::Push)?;
        assert_eq!(int_of(execute(&p)?), 3);
        assert_eq!(int_of(execute(&p)?), 3);
        assert_eq!(body_calls() - before.0, 1);
        assert_eq!(sink_calls() - before.1, 2);
    }
    Ok(())
}

// ---- 短絡との組み合わせ (§5.4) ----

/// 新しい入力で動いたが短絡したら、updated フラグが戻り、上流が値を出すまで周期ごとに pull し直す
#[test]
fn short_circuit_retries_until_value() -> JuizResult<()> {
    let maybe = new_maybe("maybe0")?;
    let p = new_add("add0", Some(RunOn::Updated))?;
    link(&maybe, &p, "a", ConnectionType::Pull)?;
    apply(&maybe, "x", -1)?;
    // 上流の最初の値 (memo が空なので一度 pull) が値なしで短絡
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 0);

    // 上流が値なしのまま、何も届いていなければ動かない
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 0);

    // b が届いたが、a は値なしなので短絡。b の updated フラグは戻る
    apply(&p, "b", 5)?;
    assert!(execute(&p)?.is_none_marked());
    assert!(p.lock()?.profile()?.last_output_none);
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 0);

    // 上流が値を出したら動き、b = 5 も使われる
    apply(&maybe, "x", 2)?;
    assert_eq!(int_of(execute(&p)?), 25);
    assert_eq!(body_calls(), 1);
    assert!(!p.lock()?.profile()?.last_output_none);
    // 使い終わったら止まる
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 1);
    Ok(())
}

// ---- conf (§5.1) ----

/// conf の `run_on: updated` が instance の manifest と profile に出る
#[test]
fn conf_run_on_reaches_profile() -> JuizResult<()> {
    let m: ProcessManifest = jvalue!({
        "type_name": "add",
        "name": "add0",
        "use_memo": true,
        "run_on": "updated",
        "arguments": [
            {"name": "a", "type_name": "Int", "default": 1, "description": ""},
            {"name": "b", "type_name": "Int", "default": 2, "description": ""}
        ]
    })
    .try_into()?;
    let p = ProcessPtr::new(process_new(m, add_function)?);
    let v = serde_json::to_value(p.lock()?.profile()?)?;
    assert_eq!(v.get("run_on"), Some(&jvalue!("updated")));
    assert!(execute(&p)?.is_none_marked());
    assert_eq!(body_calls(), 0);
    Ok(())
}
