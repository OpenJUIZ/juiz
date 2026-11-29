//! 値なし (docs/spec/conditional-dataflow.md §4、issue #646)
//!
//! 戻り値を `T?` と宣言した Process の null は「値なし」。push・apply は送らず、pull は下流を短絡する。
//! 受け手の引数が `U?` なら、null を正当な値として届ける。void・型なしの Process の null は今のまま流れる

use juiz_core::prelude::*;
use juiz_sdk::types::{DataType, TypeSchema};

fn long() -> TypeSchema {
    TypeSchema::from_data_type(&DataType::Long).unwrap()
}

fn optional_long() -> TypeSchema {
    TypeSchema::from_data_type(&DataType::optional(DataType::Long)).unwrap()
}

fn i64_arg(args: &CapsuleMap, name: &str) -> JuizResult<Option<i64>> {
    args.get(name)?.lock_as_value(|v| v.as_i64())
}

/// x が負なら null (値なし)、それ以外は x * 10
fn maybe_function(args: CapsuleMap) -> JuizResult<Capsule> {
    let x = i64_arg(&args, "x")?.expect("x is not an integer");
    if x < 0 {
        return Ok(Value::Null.into());
    }
    Ok(jvalue!(x * 10).into())
}

/// v + 1。v が整数でなければエラー (値なしで呼ばれてはならない受け手)
fn inc_function(args: CapsuleMap) -> JuizResult<Capsule> {
    match i64_arg(&args, "v")? {
        Some(v) => Ok(jvalue!(v + 1).into()),
        None => Err(juiz_sdk::anyhow::anyhow!("inc was called without a value")),
    }
}

/// v が null なら -100、それ以外は v + 1 (省略可能な引数の受け手)
fn inc_opt_function(args: CapsuleMap) -> JuizResult<Capsule> {
    let c = args.get("v")?;
    if c.is_none_marked() {
        return Err(juiz_sdk::anyhow::anyhow!(
            "the none mark must be removed before the body"
        ));
    }
    match c.lock_as_value(|v| v.as_i64())? {
        Some(v) => Ok(jvalue!(v + 1).into()),
        None => Ok(jvalue!(-100).into()),
    }
}

/// a + b
fn add_function(args: CapsuleMap) -> JuizResult<Capsule> {
    let a = i64_arg(&args, "a")?.ok_or_else(|| juiz_sdk::anyhow::anyhow!("a is missing"))?;
    let b = i64_arg(&args, "b")?.ok_or_else(|| juiz_sdk::anyhow::anyhow!("b is missing"))?;
    Ok(jvalue!(a + b).into())
}

fn null_function(_args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(Value::Null.into())
}

/// 受け取った引数を { "got": 値 } で返す (型なしの受け手)
fn got_function(args: CapsuleMap) -> JuizResult<Capsule> {
    let v = args.get("v")?.lock_as_value(|v| v.clone())?;
    Ok(jvalue!({ "got": v }).into())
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

/// (v: long) -> long
fn new_inc(name: &str) -> JuizResult<ProcessPtr> {
    let m = ProcessManifest::new("inc")
        .name(name)
        .use_memo(true)
        .add_typed_arg("v", "input", long(), jvalue!(0))?
        .set_output_schema(Some(long()))?;
    Ok(ProcessPtr::new(process_new(m, inc_function)?))
}

/// (v: long?) -> long
fn new_inc_opt(name: &str) -> JuizResult<ProcessPtr> {
    let m = ProcessManifest::new("inc_opt")
        .name(name)
        .use_memo(true)
        .add_typed_arg("v", "input", optional_long(), jvalue!(0))?
        .set_output_schema(Some(long()))?;
    Ok(ProcessPtr::new(process_new(m, inc_opt_function)?))
}

/// (a: long, b: long) -> long
fn new_add(name: &str) -> JuizResult<ProcessPtr> {
    let m = ProcessManifest::new("add")
        .name(name)
        .use_memo(true)
        .add_typed_arg("a", "input", long(), jvalue!(0))?
        .add_typed_arg("b", "input", long(), jvalue!(0))?
        .set_output_schema(Some(long()))?;
    Ok(ProcessPtr::new(process_new(m, add_function)?))
}

/// 引数なしで null を返す。`void` なら戻り値の型は null、そうでなければ型なし
fn new_null_source(name: &str, void: bool) -> JuizResult<ProcessPtr> {
    let mut m = ProcessManifest::new("null_source")
        .name(name)
        .use_memo(false);
    if void {
        m = m.set_output_schema(Some(TypeSchema::from_data_type(&DataType::Null).unwrap()))?;
    }
    Ok(ProcessPtr::new(process_new(m, null_function)?))
}

/// (v) -> { got: v } (型なしの引数)
fn new_got(name: &str) -> JuizResult<ProcessPtr> {
    let m = ProcessManifest::new("got")
        .name(name)
        .use_memo(true)
        .add_object_arg("v", "input", jvalue!("default"));
    Ok(ProcessPtr::new(process_new(m, got_function)?))
}

fn link(src: &ProcessPtr, dst: &ProcessPtr, arg: &str, t: ConnectionType) -> JuizResult<()> {
    connect(
        src.clone(),
        dst.clone(),
        &ConnectionManifest::new(t, src.identifier(), arg.to_owned(), dst.identifier()),
    )?;
    Ok(())
}

fn set_x(p: &ProcessPtr, x: i64) -> JuizResult<()> {
    p.lock_mut()?.p_apply("x", jvalue!(x).into())?;
    Ok(())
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

fn last_output_none(p: &ProcessPtr) -> JuizResult<bool> {
    Ok(p.lock()?.profile()?.last_output_none)
}

// ---- 値なしになるかどうか (§4.1・§4.4・§4.5) ----

/// 省略可能な戻り値の null は値なし。memo は前の値のまま、profile に印が出る
#[test]
fn optional_output_null_is_none_and_keeps_memo() -> JuizResult<()> {
    let p = new_maybe("none_memo")?;
    assert_eq!(int_of(p.lock()?.execute()?), 10);
    assert!(!last_output_none(&p)?);

    set_x(&p, -1)?;
    let out = p.lock()?.execute()?;
    assert!(out.is_none_marked());
    // get_output は前の値、profile に「直近は値なし」
    assert_eq!(output_of(&p)?, Some(10));
    assert!(last_output_none(&p)?);
    // 入力が変わらなければ、memo の前の値ではなく値なしを返す
    assert!(!p.lock()?.is_updated()?);
    assert!(p.lock()?.invoke()?.is_none_marked());

    set_x(&p, 2)?;
    assert_eq!(int_of(p.lock()?.execute()?), 20);
    assert!(!last_output_none(&p)?);
    Ok(())
}

/// 一度も値を出していない Process が値なしを返しても、毎回 updated にはならない (§4.4)
#[test]
fn none_without_memo_is_not_updated() -> JuizResult<()> {
    let p = new_maybe("none_fresh")?;
    set_x(&p, -1)?;
    assert!(p.lock()?.execute()?.is_none_marked());
    assert_eq!(output_of(&p)?, None);
    assert!(!p.lock()?.is_updated()?);
    Ok(())
}

/// call は印を付けず、last_output_none も変えない (§4.5)
#[test]
fn call_returns_plain_null() -> JuizResult<()> {
    let p = new_maybe("none_call")?;
    let out = p.lock()?.call(vec![("x", jvalue!(-1))].into())?;
    assert!(out.is_null());
    assert!(!out.is_none_marked());
    assert!(!last_output_none(&p)?);
    Ok(())
}

/// profile の JSON には true のときだけ last_output_none が出る (§6)
#[test]
fn profile_json_has_last_output_none_only_when_true() -> JuizResult<()> {
    let p = new_maybe("none_profile_json")?;
    p.lock()?.execute()?;
    let v = serde_json::to_value(p.lock()?.profile()?)?;
    assert!(v.get("last_output_none").is_none());
    set_x(&p, -1)?;
    p.lock()?.execute()?;
    let v = serde_json::to_value(p.lock()?.profile()?)?;
    assert_eq!(v.get("last_output_none"), Some(&jvalue!(true)));
    // 読み戻せる
    let back: ProcessProfile = serde_json::from_value(v)?;
    assert!(back.last_output_none);
    Ok(())
}

// ---- push (§4.2) ----

/// 受け手 U: 値なしは送らず、下流を execute しない
#[test]
fn push_does_not_send_none() -> JuizResult<()> {
    let src = new_maybe("push_src")?;
    let dst = new_inc("push_dst")?;
    link(&src, &dst, "v", ConnectionType::Push)?;
    src.lock()?.execute()?;
    assert_eq!(output_of(&dst)?, Some(11));

    set_x(&src, -1)?;
    // 下流が null で呼ばれれば inc はエラーを返すので、execute が成功すれば呼ばれていない
    assert!(src.lock()?.execute()?.is_none_marked());
    assert_eq!(output_of(&dst)?, Some(11));
    Ok(())
}

/// 受け手 U?: null を送って下流を実行する
#[test]
fn push_sends_null_to_optional_argument() -> JuizResult<()> {
    let src = new_maybe("push_opt_src")?;
    let dst = new_inc_opt("push_opt_dst")?;
    link(&src, &dst, "v", ConnectionType::Push)?;
    set_x(&src, -1)?;
    src.lock()?.execute()?;
    assert_eq!(output_of(&dst)?, Some(-100));
    Ok(())
}

// ---- apply (§4.2) ----

/// 受け手 U: 値なしは送らず、バッファも updated も変えない
#[test]
fn apply_does_not_send_none() -> JuizResult<()> {
    let src = new_maybe("apply_none_src")?;
    let dst = new_inc("apply_none_dst")?;
    link(&src, &dst, "v", ConnectionType::Apply)?;
    src.lock()?.execute()?;
    assert!(dst.lock()?.is_updated()?);
    assert_eq!(int_of(dst.lock()?.execute()?), 11);
    assert!(!dst.lock()?.is_updated()?);

    set_x(&src, -1)?;
    src.lock()?.execute()?;
    assert!(!dst.lock()?.is_updated()?);
    assert_eq!(int_of(dst.lock()?.execute()?), 11);
    Ok(())
}

/// 受け手 U?: null をバッファに入れて updated を立てる
#[test]
fn apply_sends_null_to_optional_argument() -> JuizResult<()> {
    let src = new_maybe("apply_opt_src")?;
    let dst = new_inc_opt("apply_opt_dst")?;
    link(&src, &dst, "v", ConnectionType::Apply)?;
    assert_eq!(int_of(dst.lock()?.execute()?), 1);
    set_x(&src, -1)?;
    src.lock()?.execute()?;
    assert!(dst.lock()?.is_updated()?);
    assert_eq!(int_of(dst.lock()?.execute()?), -100);
    Ok(())
}

// ---- pull (§4.3) ----

/// 受け手 U: 下流は短絡し、本体を呼ばず値なしになる。memo は前の値のまま
#[test]
fn pull_short_circuits() -> JuizResult<()> {
    let src = new_maybe("pull_src")?;
    let dst = new_inc("pull_dst")?;
    link(&src, &dst, "v", ConnectionType::Pull)?;
    assert_eq!(int_of(dst.lock()?.execute()?), 11);

    set_x(&src, -1)?;
    assert!(dst.lock()?.is_updated()?);
    // inc は null で呼ばれるとエラーなので、成功すれば本体は呼ばれていない
    assert!(dst.lock()?.execute()?.is_none_marked());
    assert_eq!(output_of(&dst)?, Some(11));
    assert!(last_output_none(&dst)?);

    set_x(&src, 4)?;
    assert_eq!(int_of(dst.lock()?.execute()?), 41);
    assert!(!last_output_none(&dst)?);
    Ok(())
}

/// 受け手 U?: 短絡せず、印のない null を渡して本体を呼ぶ
#[test]
fn pull_passes_null_to_optional_argument() -> JuizResult<()> {
    let src = new_maybe("pull_opt_src")?;
    let dst = new_inc_opt("pull_opt_dst")?;
    link(&src, &dst, "v", ConnectionType::Pull)?;
    set_x(&src, -1)?;
    assert_eq!(int_of(dst.lock()?.execute()?), -100);
    assert!(!last_output_none(&dst)?);
    Ok(())
}

/// 短絡したとき、この invoke で下ろした inlet の updated フラグを戻す (§4.3)
#[test]
fn short_circuit_restores_updated_flags() -> JuizResult<()> {
    let src = new_maybe("restore_src")?;
    let dst = new_add("restore_dst")?;
    link(&src, &dst, "a", ConnectionType::Pull)?;
    set_x(&src, -1)?;
    dst.lock_mut()?.p_apply("b", jvalue!(5).into())?;
    assert!(dst.lock()?.execute()?.is_none_marked());
    // b の値はまだ使われていないので、updated のまま
    assert!(dst.lock()?.is_updated()?);
    assert!(dst.lock()?.execute()?.is_none_marked());
    set_x(&src, 1)?;
    assert_eq!(int_of(dst.lock()?.execute()?), 15);
    assert!(!dst.lock()?.is_updated()?);
    Ok(())
}

/// pull の接続が複数あり、1 つでも値を返したら短絡しない (§4.3)
#[test]
fn pull_uses_value_when_any_connection_has_one() -> JuizResult<()> {
    let none_src = new_maybe("multi_none_src")?;
    let value_src = new_maybe("multi_value_src")?;
    let dst = new_inc("multi_dst")?;
    link(&value_src, &dst, "v", ConnectionType::Pull)?;
    link(&none_src, &dst, "v", ConnectionType::Pull)?;
    set_x(&none_src, -1)?;
    set_x(&value_src, 3)?;
    assert_eq!(int_of(dst.lock()?.execute()?), 31);
    Ok(())
}

// ---- 伝わり (§4.3) ----

/// 短絡した下流の値なしは、戻り値が `T?` でなくても、その先の pull・push に伝わる
#[test]
fn short_circuit_propagates() -> JuizResult<()> {
    let src = new_maybe("chain_src")?;
    let mid = new_inc("chain_mid")?;
    let pulled = new_inc("chain_pulled")?;
    let pushed = new_inc("chain_pushed")?;
    link(&src, &mid, "v", ConnectionType::Pull)?;
    link(&mid, &pulled, "v", ConnectionType::Pull)?;
    link(&mid, &pushed, "v", ConnectionType::Push)?;
    assert_eq!(int_of(pulled.lock()?.execute()?), 12);
    mid.lock()?.execute()?;
    assert_eq!(output_of(&pushed)?, Some(12));

    set_x(&src, -1)?;
    assert!(pulled.lock()?.execute()?.is_none_marked());
    assert_eq!(output_of(&pulled)?, Some(12));
    assert!(mid.lock()?.execute()?.is_none_marked());
    assert_eq!(output_of(&pushed)?, Some(12));
    Ok(())
}

// ---- void・型なし (§4.1) ----

/// void と型なしの Process の null は今のまま流れ、下流は実行される
#[test]
fn void_and_untyped_null_still_flow() -> JuizResult<()> {
    for (name, void) in [("void", true), ("untyped", false)] {
        let src = new_null_source(&format!("{name}_src"), void)?;
        let pushed = new_got(&format!("{name}_pushed"))?;
        let pulled = new_got(&format!("{name}_pulled"))?;
        link(&src, &pushed, "v", ConnectionType::Push)?;
        link(&src, &pulled, "v", ConnectionType::Pull)?;
        let out = src.lock()?.execute()?;
        assert!(out.is_null() && !out.is_none_marked(), "{name}");
        assert_eq!(
            pushed.lock()?.get_output().lock_as_value(|v| v.clone())?,
            jvalue!({ "got": null }),
            "{name}"
        );
        assert_eq!(
            pulled.lock()?.execute()?.lock_as_value(|v| v.clone())?,
            jvalue!({ "got": null }),
            "{name}"
        );
        assert!(!last_output_none(&src)?, "{name}");
    }
    Ok(())
}

// ---- 接続時の型検査 (§4.7) ----

/// `T?` → `U` は push・pull・apply の接続ではつながる。void → `U` は今のままつながらない
#[test]
fn optional_output_connects_to_plain_argument() -> JuizResult<()> {
    for (i, t) in [
        ConnectionType::Push,
        ConnectionType::Pull,
        ConnectionType::Apply,
    ]
    .into_iter()
    .enumerate()
    {
        let src = new_maybe(&format!("typecheck_src{i}"))?;
        let dst = new_inc(&format!("typecheck_dst{i}"))?;
        link(&src, &dst, "v", t)?;
    }
    let void = new_null_source("typecheck_void", true)?;
    let dst = new_inc("typecheck_void_dst")?;
    assert!(link(&void, &dst, "v", ConnectionType::Push).is_err());
    Ok(())
}
