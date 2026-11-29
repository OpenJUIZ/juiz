//! apply 接続 (docs/spec/conditional-dataflow.md §3、issue #645)
//!
//! 上流の execute の後、出力を下流の inlet のバッファに入れて updated を立てるだけで、下流は実行しない

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use juiz_core::prelude::*;
use juiz_sdk::process_identifier::ProcessIdentifier;

use crate::common;

fn new_process(name: &str) -> JuizResult<ProcessPtr> {
    Ok(ProcessPtr::new(common::new_increment_process_use_memo(
        name,
    )?))
}

fn apply_manifest(src: &ProcessPtr, arg_name: &str, dst: &ProcessPtr) -> ConnectionManifest {
    ConnectionManifest::new(
        ConnectionType::Apply,
        src.identifier(),
        arg_name.to_owned(),
        dst.identifier(),
    )
}

fn int_of(c: JuizResult<CapsulePtr>) -> i64 {
    c.expect("failed")
        .lock_as_value(|v| v.as_i64().expect("not an integer"))
        .unwrap()
}

fn output_of(p: &ProcessPtr) -> JuizResult<Option<i64>> {
    let out = p.lock()?.get_output();
    if out.is_empty()? {
        return Ok(None);
    }
    Ok(Some(out.lock_as_value(|v| v.as_i64().unwrap())?))
}

/// 決まった時間で終わらなければ止まったとみなす (apply の輪でロックを待ち合わないこと、§3.2)
fn within_seconds(secs: u64, f: impl FnOnce() -> JuizResult<()> + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(r) => r.expect("failed"),
        Err(_) => panic!("did not finish in {secs} seconds (deadlock?)"),
    }
}

#[test]
fn connection_type_apply_is_read_in_any_case() -> JuizResult<()> {
    for s in ["apply", "Apply", "APPLY"] {
        assert_eq!(ConnectionType::from(s), ConnectionType::Apply);
        let t: ConnectionType = serde_json::from_value(jvalue!(s))?;
        assert_eq!(t, ConnectionType::Apply);
    }
    assert_eq!(ConnectionType::Apply.to_string(), "Apply");
    assert_eq!(
        serde_json::to_value(ConnectionType::Apply)?,
        jvalue!("Apply")
    );
    // push・pull も小文字で読める
    let t: ConnectionType = serde_json::from_value(jvalue!("push"))?;
    assert_eq!(t, ConnectionType::Push);
    Ok(())
}

/// apply では下流は実行されず、updated が立ち、次の execute で値が使われる
#[test]
fn apply_binds_value_without_executing_destination() -> JuizResult<()> {
    let p1 = new_process("apply_src")?;
    let p2 = new_process("apply_dst")?;
    let profile = connect(p1.clone(), p2.clone(), &apply_manifest(&p1, "arg1", &p2))?;
    assert_eq!(profile.connection_type, ConnectionType::Apply);

    // 一度動かして memo を作り、updated を下ろす
    assert_eq!(int_of(p2.lock()?.execute()), 2);
    assert!(!p2.lock()?.is_updated()?);

    // 上流を p_apply して execute すると、出力 11 が下流の arg1 に入る
    p1.lock_mut()?.p_apply("arg1", jvalue!(10).into())?;
    assert_eq!(int_of(p1.lock()?.execute()), 11);
    // 下流は実行されていない (出力は前のまま) が、updated になっている
    assert_eq!(output_of(&p2)?, Some(2));
    assert!(p2.lock()?.is_updated()?);
    // 下流の次の execute で、届いた値が使われる
    assert_eq!(int_of(p2.lock()?.execute()), 12);
    assert!(!p2.lock()?.is_updated()?);
    // 値はバッファに残る
    assert_eq!(int_of(p2.lock()?.execute()), 12);
    Ok(())
}

/// 一度も実行していない下流も、apply では実行されない
#[test]
fn apply_does_not_execute_fresh_destination() -> JuizResult<()> {
    let p1 = new_process("apply_src_fresh")?;
    let p2 = new_process("apply_dst_fresh")?;
    connect(p1.clone(), p2.clone(), &apply_manifest(&p1, "arg1", &p2))?;
    p1.lock()?.execute()?;
    assert_eq!(output_of(&p2)?, None);
    assert_eq!(int_of(p2.lock()?.execute()), 3);
    Ok(())
}

/// バッファは 1 つで、下流が動く前に 2 回 apply したら後の値が残る (§3.1)
#[test]
fn later_apply_wins() -> JuizResult<()> {
    let p1 = new_process("apply_src_twice")?;
    let p2 = new_process("apply_dst_twice")?;
    connect(p1.clone(), p2.clone(), &apply_manifest(&p1, "arg1", &p2))?;
    p1.lock_mut()?.p_apply("arg1", jvalue!(10).into())?;
    p1.lock()?.execute()?;
    p1.lock_mut()?.p_apply("arg1", jvalue!(20).into())?;
    p1.lock()?.execute()?;
    assert_eq!(int_of(p2.lock()?.execute()), 22);
    Ok(())
}

/// 上流が pull されたとき (invoke) と call では apply しない (§3.1)
#[test]
fn invoke_and_call_do_not_apply() -> JuizResult<()> {
    let p1 = new_process("apply_src_invoke")?;
    let p2 = new_process("apply_dst_invoke")?;
    connect(p1.clone(), p2.clone(), &apply_manifest(&p1, "arg1", &p2))?;
    assert_eq!(int_of(p2.lock()?.execute()), 2);
    p1.lock_mut()?.p_apply("arg1", jvalue!(10).into())?;
    assert_eq!(int_of(p1.lock()?.invoke()), 11);
    let mut args = CapsuleMap::new();
    args.insert("arg1".to_owned(), jvalue!(30).into());
    assert_eq!(int_of(p1.lock()?.call(args)), 31);
    assert!(!p2.lock()?.is_updated()?);
    assert_eq!(int_of(p2.lock()?.execute()), 2);
    Ok(())
}

/// 上流が push で動かされたときも apply する (§3.1)
#[test]
fn push_by_also_applies() -> JuizResult<()> {
    let p0 = new_process("apply_push_head")?;
    let p1 = new_process("apply_push_mid")?;
    let p2 = new_process("apply_push_tail")?;
    connect(
        p0.clone(),
        p1.clone(),
        &ConnectionManifest::new(
            ConnectionType::Push,
            p0.identifier(),
            "arg1".to_owned(),
            p1.identifier(),
        ),
    )?;
    connect(p1.clone(), p2.clone(), &apply_manifest(&p1, "arg1", &p2))?;
    // p0 (1+1=2) -push-> p1 (3) -apply-> p2
    p0.lock()?.execute()?;
    assert_eq!(output_of(&p1)?, Some(3));
    assert_eq!(output_of(&p2)?, None);
    assert_eq!(int_of(p2.lock()?.execute()), 4);
    Ok(())
}

/// apply の updated は pull の下流からも見え、下流の memo が無効になる (§3.1)
#[test]
fn apply_invalidates_memo_of_pull_downstream() -> JuizResult<()> {
    let p1 = new_process("apply_chain_src")?;
    let p2 = new_process("apply_chain_mid")?;
    let p3 = new_process("apply_chain_tail")?;
    connect(p1.clone(), p2.clone(), &apply_manifest(&p1, "arg1", &p2))?;
    connect(
        p2.clone(),
        p3.clone(),
        &ConnectionManifest::new(
            ConnectionType::Pull,
            p2.identifier(),
            "arg1".to_owned(),
            p3.identifier(),
        ),
    )?;
    // p3 は p2 (1+1=2) を pull して 3
    assert_eq!(int_of(p3.lock()?.invoke()), 3);
    assert!(!p3.lock()?.is_updated()?);

    // p1 (10+1=11) を execute すると p2 に apply され、p3 から updated が見える
    p1.lock_mut()?.p_apply("arg1", jvalue!(10).into())?;
    p1.lock()?.execute()?;
    assert!(p3.lock()?.is_updated()?);
    // p3 の memo は使われず、p2 (11+1=12) を pull し直して 13
    assert_eq!(int_of(p3.lock()?.invoke()), 13);
    assert!(!p3.lock()?.is_updated()?);
    Ok(())
}

/// 自分自身への apply で止まらない。前の周期の出力が次の周期の入力になる (§3.2)
#[test]
fn self_apply_does_not_deadlock() -> JuizResult<()> {
    let p = new_process("apply_self")?;
    connect(p.clone(), p.clone(), &apply_manifest(&p, "arg1", &p))?;
    within_seconds(10, move || {
        assert_eq!(int_of(p.lock()?.execute()), 2);
        assert_eq!(int_of(p.lock()?.execute()), 3);
        assert_eq!(int_of(p.lock()?.execute()), 4);
        Ok(())
    });
    Ok(())
}

/// A -> B -> A の apply の輪を、別々のスレッドから同時に動かしても止まらない (§3.2)
#[test]
fn apply_cycle_does_not_deadlock() -> JuizResult<()> {
    let a = new_process("apply_cycle_a")?;
    let b = new_process("apply_cycle_b")?;
    connect(a.clone(), b.clone(), &apply_manifest(&a, "arg1", &b))?;
    connect(b.clone(), a.clone(), &apply_manifest(&b, "arg1", &a))?;
    within_seconds(30, move || {
        let spawn = |p: ProcessPtr| {
            thread::spawn(move || -> JuizResult<()> {
                for _ in 0..500 {
                    p.lock()?.execute()?;
                }
                Ok(())
            })
        };
        let ta = spawn(a.clone());
        let tb = spawn(b.clone());
        ta.join().unwrap()?;
        tb.join().unwrap()?;
        // 交互に動かすと、1 ずつ増えながら行き来する
        let x = int_of(a.lock()?.execute());
        assert_eq!(int_of(b.lock()?.execute()), x + 1);
        assert_eq!(int_of(a.lock()?.execute()), x + 2);
        Ok(())
    });
    Ok(())
}

/// 知らない接続の型は作るときにエラーになる (§7.1)
#[test]
fn unknown_connection_type_is_error() -> JuizResult<()> {
    let p1 = new_process("unknown_src")?;
    let p2 = new_process("unknown_dst")?;
    let manifest = ConnectionManifest::new(
        ConnectionType::from("bogus"),
        p1.identifier(),
        "arg1".to_owned(),
        p2.identifier(),
    );
    assert_eq!(manifest.connection_type, ConnectionType::Unknown);
    let err = connect(p1.clone(), p2.clone(), &manifest).unwrap_err();
    assert!(
        matches!(
            err.downcast_ref::<JuizError>(),
            Some(JuizError::ConnectionTypeError { .. })
        ),
        "{err:?}"
    );
    // どちらにも接続は残らない
    assert!(p1.lock()?.destination_connections()?.is_empty());
    assert!(p2.lock()?.source_connections()?.is_empty());
    Ok(())
}

fn system_manifest(connection_type: &str) -> Value {
    jvalue!({
        "name": "apply_conf_test",
        "option": { "http_broker": { "start": false } },
        "plugins": {
            "process_factories": {
                "increment_process": { "path": "../target/debug" }
            }
        },
        "processes": [
            { "type_name": "increment_process", "name": "inc0", "p_apply": { "arg1": 10 } },
            { "type_name": "increment_process", "name": "inc1" }
        ],
        "connections": [
            {
                "connection_type": connection_type,
                "source": { "name": "inc0", "type_name": "increment_process" },
                "destination": { "name": "inc1", "type_name": "increment_process" },
                "arg_name": "arg1"
            }
        ]
    })
}

/// conf の connection_type: apply (小文字も可) で apply 接続を作れる (§3.3)
#[test]
fn apply_connection_from_conf() -> JuizResult<()> {
    common::logger::init();
    System::new(system_manifest("apply"))?
        .setup()?
        .run_and_do_once(|system| {
            let inc0: ProcessIdentifier =
                "core://core/process/inc0::increment_process".try_into()?;
            let inc1: ProcessIdentifier =
                "core://core/process/inc1::increment_process".try_into()?;
            let cons = system.core_broker().lock()?.connection_list(false)?;
            assert_eq!(cons.len(), 1, "{cons:?}");
            let profile = system.core_broker().lock()?.connection_profile(&cons[0])?;
            assert_eq!(profile.connection_type, ConnectionType::Apply);

            assert_eq!(
                int_of(system.core_broker().lock_mut()?.process_execute(&inc0)),
                11
            );
            // 下流は実行されず、引数に値が入っている
            let prof = system.core_broker().lock()?.process_profile(&inc1)?;
            assert_eq!(prof.argument_values.get("arg1"), Some(&jvalue!(11)));
            assert_eq!(
                int_of(system.core_broker().lock_mut()?.process_execute(&inc1)),
                12
            );
            Ok(())
        })
}

/// conf の知らない接続の型は setup のエラーになる (§7.1)
#[test]
fn unknown_connection_type_in_conf_is_error() -> JuizResult<()> {
    common::logger::init();
    assert!(System::new(system_manifest("bogus"))?.setup().is_err());
    Ok(())
}

/// ブローカー API の connection/create でも Unknown はエラーになる (§7.1)
#[test]
fn unknown_connection_type_via_broker_is_error() -> JuizResult<()> {
    common::logger::init();
    System::new(system_manifest("push"))?
        .setup()?
        .run_and_do_once(|system| {
            let inc0: ProcessIdentifier =
                "core://core/process/inc0::increment_process".try_into()?;
            let inc1: ProcessIdentifier =
                "core://core/process/inc1::increment_process".try_into()?;
            let manifest =
                ConnectionManifest::new(ConnectionType::Unknown, inc1, "arg1".to_owned(), inc0);
            assert!(system
                .core_broker()
                .lock_mut()?
                .connection_create(&manifest)
                .is_err());
            assert_eq!(
                system.core_broker().lock()?.connection_list(false)?.len(),
                1
            );
            Ok(())
        })
}
