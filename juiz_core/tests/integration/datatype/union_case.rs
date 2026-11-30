//! 接続の `case` (docs/spec/conditional-dataflow.md §10、条件付きデータフロー Step 5.2 #701)
//!
//! - 上流のレコードの union の結果の枝が `case` と合えば、包みを外した中身だけを流す
//! - 合わないときと null は、この接続にとって値なし (push・apply は送らない、pull は短絡、受け手が `U?` なら null)
//! - 接続を作るとき、上流が型なし・union でない・枝がないなら `ConnectionCaseError`。
//!   型の検査は `case` の枝のレコードと受け手の引数で行う
//!
//! プラグインは使わず、型付きの manifest の Factory をテストの中で登録する (union.rs と同じ)。
use juiz_core::prelude::*;
use juiz_sdk::{
    connections::{ConnectionManifest, ConnectionProfile},
    types::{DataType, RecordField, RecordType, TypeSchema},
};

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

fn action() -> DataType {
    DataType::record_union(vec![relocalize(), hold()]).unwrap()
}

fn schema(t: DataType) -> TypeSchema {
    TypeSchema::from_data_type(&t).unwrap()
}

/// 引数 which が "hold" なら Hold、"reloc" なら Relocalize、ほかは null (値なし)
fn decide(args: CapsuleMap) -> JuizResult<Capsule> {
    let which = args
        .get("which")?
        .lock_as_value(|v| v.as_str().map(|s| s.to_owned()))?;
    Ok(match which.as_deref() {
        Some("hold") => jvalue!({"t.nav.Hold": {"reason": "busy"}}).into(),
        Some("reloc") => jvalue!({"t.nav.Relocalize": {"hint": 1.5}}).into(),
        _ => Value::Null.into(),
    })
}

fn make_hold(_args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!({"reason": "plain"}).into())
}

fn echo(args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(args.get("v")?.lock_as_value(|v| v.clone())?.into())
}

/// 受け手の引数が省略可能 (`Hold?`) のとき、null が届いたかを見えるようにする
fn echo_opt(args: CapsuleMap) -> JuizResult<Capsule> {
    let v = args.get("v")?.lock_as_value(|v| v.clone())?;
    Ok(jvalue!({ "got": v }).into())
}

fn register(system: &System) -> JuizResult<()> {
    let factories: Vec<(ProcessManifest, fn(CapsuleMap) -> JuizResult<Capsule>)> = vec![
        (
            ProcessManifest::new("decide")
                .add_object_arg("which", "", jvalue!("hold"))
                .set_output_schema(Some(schema(DataType::optional(action()))))?,
            decide,
        ),
        (
            ProcessManifest::new("make_hold").set_output_schema(Some(schema(hold())))?,
            make_hold,
        ),
        (
            ProcessManifest::new("read_hold")
                .use_memo(true)
                .add_typed_arg("v", "", schema(hold()), Value::Null)?,
            echo,
        ),
        (
            ProcessManifest::new("read_relocalize")
                .use_memo(true)
                .add_typed_arg("v", "", schema(relocalize()), Value::Null)?,
            echo,
        ),
        (
            ProcessManifest::new("read_hold_opt")
                .use_memo(true)
                .add_typed_arg("v", "", schema(DataType::optional(hold())), Value::Null)?,
            echo_opt,
        ),
        (
            ProcessManifest::new("untyped")
                .use_memo(true)
                .add_object_arg("v", "", Value::Null),
            echo,
        ),
    ];
    let mut cb = system.core_broker().lock_mut()?;
    for (manifest, function) in factories {
        let type_name = manifest.type_name.clone();
        let pf = process_factory_create(manifest, function)?;
        cb.worker_mut()
            .store_mut()
            .processes
            .register_factory(&type_name, pf)?;
    }
    Ok(())
}

fn create(system: &System, type_name: &str, name: &str) -> JuizResult<ProcessPtr> {
    system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .create_process_ref(&ProcessManifest::new(type_name).name(name))
}

fn connect(
    system: &System,
    connection_type: ConnectionType,
    src: &ProcessPtr,
    dst: &ProcessPtr,
    case: &str,
) -> JuizResult<ConnectionProfile> {
    let manifest = ConnectionManifest::new(
        connection_type,
        src.identifier(),
        "v".to_owned(),
        dst.identifier(),
    )
    .with_case(Some(case.to_owned()));
    system
        .core_broker()
        .lock_mut()?
        .connection_create(&manifest)
}

fn which(p: &ProcessPtr, w: &str) -> JuizResult<()> {
    p.lock_mut()?.p_apply("which", jvalue!(w).into())?;
    Ok(())
}

/// 出力の memo。まだ一度も実行していなければ null
fn output_of(p: &ProcessPtr) -> JuizResult<Value> {
    let out = p.lock()?.get_output();
    if out.is_null() || !out.is_value()? {
        return Ok(Value::Null);
    }
    out.lock_as_value(|v| v.clone())
}

fn run(name: &str, f: impl Fn(&mut System) -> JuizResult<()>) -> JuizResult<()> {
    crate::common::logger::init();
    System::new(jvalue!({
        "name": name,
        "option": { "http_broker": { "start": false } },
    }))?
    .setup()?
    .run_and_do_once(|system| {
        register(system)?;
        f(system)
    })
}

#[test]
fn push_case_sends_only_matching_branch() -> JuizResult<()> {
    run("case_push", |system| {
        let d = create(system, "decide", "d0")?;
        let rh = create(system, "read_hold", "rh0")?;
        let rr = create(system, "read_relocalize", "rr0")?;
        // 1 つの出口から case の違う接続を並べる (パターンマッチ)
        let profile = connect(system, ConnectionType::Push, &d, &rh, HOLD)?;
        assert_eq!(profile.case.as_deref(), Some(HOLD));
        connect(system, ConnectionType::Push, &d, &rr, RELOCALIZE)?;

        which(&d, "reloc")?;
        d.lock()?.execute()?;
        assert_eq!(output_of(&rr)?, jvalue!({"hint": 1.5}));
        assert_eq!(output_of(&rh)?, Value::Null, "Hold の接続には送らない");

        which(&d, "hold")?;
        let out = d.lock()?.execute()?;
        // 上流の結果は包んだまま。値なしにはならない
        assert!(!out.is_none_marked());
        assert!(!d.lock()?.profile()?.last_output_none);
        assert_eq!(output_of(&rh)?, jvalue!({"reason": "busy"}));
        assert_eq!(output_of(&rr)?, jvalue!({"hint": 1.5}), "前の値のまま");

        // null はどちらにも値なし
        which(&d, "none")?;
        assert!(d.lock()?.execute()?.is_none_marked());
        assert_eq!(output_of(&rh)?, jvalue!({"reason": "busy"}));
        assert_eq!(output_of(&rr)?, jvalue!({"hint": 1.5}));
        Ok(())
    })
}

#[test]
fn push_case_sends_null_to_optional_argument() -> JuizResult<()> {
    run("case_push_opt", |system| {
        let d = create(system, "decide", "d0")?;
        let ro = create(system, "read_hold_opt", "ro0")?;
        connect(system, ConnectionType::Push, &d, &ro, HOLD)?;

        which(&d, "hold")?;
        d.lock()?.execute()?;
        assert_eq!(output_of(&ro)?, jvalue!({"got": {"reason": "busy"}}));

        // 合わない枝は、受け手が Hold? なら null として届く
        which(&d, "reloc")?;
        d.lock()?.execute()?;
        assert_eq!(output_of(&ro)?, jvalue!({"got": null}));
        Ok(())
    })
}

#[test]
fn apply_case_binds_only_matching_branch() -> JuizResult<()> {
    run("case_apply", |system| {
        let d = create(system, "decide", "d0")?;
        let rr = create(system, "read_relocalize", "rr0")?;
        connect(system, ConnectionType::Apply, &d, &rr, RELOCALIZE)?;
        // 一度実行して memo を埋める (memo が空のうちは updated)
        rr.lock()?.execute()?;
        assert!(!rr.lock()?.is_updated()?);

        which(&d, "hold")?;
        d.lock()?.execute()?;
        assert!(!rr.lock()?.is_updated()?, "合わない枝は拘束しない");

        which(&d, "reloc")?;
        d.lock()?.execute()?;
        assert!(rr.lock()?.is_updated()?);
        let got = rr.lock()?.execute()?.lock_as_value(|v| v.clone())?;
        assert_eq!(got, jvalue!({"hint": 1.5}));
        Ok(())
    })
}

#[test]
fn pull_case_short_circuits_on_other_branch() -> JuizResult<()> {
    run("case_pull", |system| {
        let d = create(system, "decide", "d0")?;
        let rh = create(system, "read_hold", "rh0")?;
        let untyped = create(system, "untyped", "u0")?;
        connect(system, ConnectionType::Pull, &d, &rh, HOLD)?;
        // 受け手が型なしでも case は使える
        connect(system, ConnectionType::Pull, &d, &untyped, RELOCALIZE)?;

        which(&d, "hold")?;
        let got = rh.lock()?.execute()?.lock_as_value(|v| v.clone())?;
        assert_eq!(got, jvalue!({"reason": "busy"}));
        assert!(
            untyped.lock()?.execute()?.is_none_marked(),
            "合わない枝は短絡"
        );
        assert!(untyped.lock()?.profile()?.last_output_none);

        which(&d, "reloc")?;
        assert!(rh.lock()?.execute()?.is_none_marked(), "合わない枝は短絡");
        assert_eq!(
            output_of(&rh)?,
            jvalue!({"reason": "busy"}),
            "memo は前の値のまま"
        );
        let got = untyped.lock()?.execute()?.lock_as_value(|v| v.clone())?;
        assert_eq!(got, jvalue!({"hint": 1.5}));
        Ok(())
    })
}

fn case_error(r: JuizResult<ConnectionProfile>) -> JuizError {
    r.expect_err("the connection must not be created")
        .downcast::<JuizError>()
        .expect("JuizError")
}

#[test]
fn case_is_checked_when_connecting() -> JuizResult<()> {
    run("case_check", |system| {
        let d = create(system, "decide", "d0")?;
        let mh = create(system, "make_hold", "mh0")?;
        let u = create(system, "untyped", "u0")?;
        let rh = create(system, "read_hold", "rh0")?;

        // 枝にない完全名 (名前空間を省いた名前も完全名ではない)
        for case in ["t.nav.Missing", "Hold"] {
            let e = case_error(connect(system, ConnectionType::Push, &d, &rh, case));
            assert!(matches!(e, JuizError::ConnectionCaseError { .. }), "{e}");
        }
        // 上流がレコードの union でない
        let e = case_error(connect(system, ConnectionType::Push, &mh, &rh, HOLD));
        assert!(matches!(e, JuizError::ConnectionCaseError { .. }), "{e}");
        // 上流が型なし
        let e = case_error(connect(system, ConnectionType::Push, &u, &rh, HOLD));
        assert!(matches!(e, JuizError::ConnectionCaseError { .. }), "{e}");
        // 枝のレコードと受け手の引数で型を検査する
        let e = case_error(connect(system, ConnectionType::Pull, &d, &rh, RELOCALIZE));
        assert!(matches!(e, JuizError::TypeIncompatibleError { .. }), "{e}");
        Ok(())
    })
}

#[test]
fn case_in_conf_connections() -> JuizResult<()> {
    run("case_conf", |system| {
        let d = create(system, "decide", "d0")?;
        let rh = create(system, "read_hold", "rh0")?;
        // conf の connections の要素と同じ JSON (case は文字列)
        let manifest: ConnectionManifest = serde_json::from_value(jvalue!({
            "connection_type": "push",
            "source_process_id": d.identifier(),
            "destination_process_id": rh.identifier(),
            "arg_name": "v",
            "case": HOLD,
        }))?;
        assert_eq!(manifest.case.as_deref(), Some(HOLD));
        let profile = system
            .core_broker()
            .lock_mut()?
            .connection_create(&manifest)?;
        which(&d, "reloc")?;
        d.lock()?.execute()?;
        assert_eq!(output_of(&rh)?, Value::Null);
        which(&d, "hold")?;
        d.lock()?.execute()?;
        assert_eq!(output_of(&rh)?, jvalue!({"reason": "busy"}));
        // 接続の profile の JSON にも case が出る
        assert_eq!(serde_json::to_value(&profile)?["case"], jvalue!(HOLD));
        let v: Value = profile.into();
        assert_eq!(v["case"], jvalue!(HOLD));
        Ok(())
    })
}
