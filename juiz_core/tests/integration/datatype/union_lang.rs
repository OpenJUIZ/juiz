//! C++・Haskell・Zig・Python のレコードの union (datatype.md §3.5・§11.1、条件付きデータフロー Step 5.3 #702)
//!
//! 各言語の `<prefix>_decide(distance: double) -> Action?` と `<prefix>_act(action: Action) -> string` を使う
//! (Action は juiz_idl/test_package/idl/nav.jidl の `union Action { null, Relocalize, Hold };`)。
//!
//! - manifest の型参照: 戻り値は宣言どおり null が先頭の union、引数は null を除いた union。指紋は Rust と同じ
//! - 値: 完全名を鍵にした 1 鍵のオブジェクト。別名の鍵 (robot.nav.Wait) も読む。null は値なし
//! - 接続: case のない push は union のまま届き、`case: robot.nav.Hold` の push は Hold のときだけ中身が届く
//!
//! C++ の例は scripts/test.sh でビルドされている前提。Haskell・Zig は無ければ飛ばす (datatype/haskell.rs・zig.rs と同じ)。

use juiz_core::prelude::*;
use juiz_sdk::{connections::ConnectionManifest, process_identifier::ProcessIdentifier};

struct Lang {
    component: &'static str,
    language: &'static str,
    path: &'static str,
    prefix: &'static str,
}

const CPP: Lang = Lang {
    component: "cpp_typed_component",
    language: "c++",
    path: "../target/debug",
    prefix: "cpp",
};
const HASKELL: Lang = Lang {
    component: "typed_component_hs",
    language: "haskell",
    path: "../target",
    prefix: "hs",
};
const ZIG: Lang = Lang {
    component: "typed_component_zig",
    language: "zig",
    path: "../target",
    prefix: "zig",
};
const PYTHON: Lang = Lang {
    component: "py_union_component",
    language: "python",
    path: "tests/python",
    prefix: "py",
};

/// `union { null, robot.nav.Relocalize, robot.nav.Hold }` の指紋 (juiz-idl が nav.jidl から作るものと同じ)
const ACTION_OPT_FINGERPRINT: &str =
    "sha256:bce6b7a11f52f5e21a3de5d79053f32d7f564a0e719ecd2ba2c3845ad670bdd8";
/// `union { robot.nav.Relocalize, robot.nav.Hold }` の指紋
const ACTION_FINGERPRINT: &str =
    "sha256:d119ad7c9cc3a8c97052b1df11dd6222e6797e74e0bf1ccefda51a86fc4541dc";

fn conf(lang: &Lang) -> Value {
    let mut components = serde_json::Map::new();
    components.insert(
        lang.component.to_owned(),
        jvalue!({ "language": lang.language, "path": lang.path }),
    );
    let processes: Vec<Value> = ["decide", "act"]
        .iter()
        .map(|p| {
            let t = format!("{}_{p}", lang.prefix);
            jvalue!({ "type_name": t, "name": format!("{t}0"), "use_memo": true })
        })
        .collect();
    jvalue!({
        "name": format!("{}_union_lang_test", lang.prefix),
        "option": {
            "http_broker": { "start": false },
            // Python プラグインの位置 (tests/python) からの相対パス
            "pythonpath": ["../../../bindings/pyjuiz", "../../../bindings/pyjuiz/test/gen"]
        },
        "plugins": { "components": components },
        "processes": processes,
    })
}

fn process(system: &System, type_name: &str) -> JuizResult<ProcessPtr> {
    let id: ProcessIdentifier =
        format!("core://core/process/{type_name}0::{type_name}").try_into()?;
    system
        .core_broker()
        .lock()?
        .worker()
        .store()
        .processes
        .get(&id.to_string())
        .cloned()
}

/// 引数 v をそのまま返す記録係 (memo あり)。push で届いたかを出力で見る
fn register_recorder(system: &System, name: &str) -> JuizResult<ProcessPtr> {
    fn echo(args: CapsuleMap) -> JuizResult<Capsule> {
        Ok(args.get("v")?.lock_as_value(|v| v.clone())?.into())
    }
    let type_name = "union_lang_recorder";
    let mut cb = system.core_broker().lock_mut()?;
    if cb.worker().store().processes.factory(type_name).is_err() {
        let manifest = ProcessManifest::new(type_name)
            .use_memo(true)
            .add_object_arg("v", "", jvalue!(null));
        cb.worker_mut()
            .store_mut()
            .processes
            .register_factory(type_name, process_factory_create(manifest, echo)?)?;
    }
    cb.worker_mut()
        .create_process_ref(&ProcessManifest::new(type_name).name(name))
}

fn output(p: &ProcessPtr) -> JuizResult<Option<Value>> {
    let out = p.lock()?.get_output();
    if out.is_empty()? {
        return Ok(None);
    }
    Ok(Some(out.lock_as_value(|v| v.clone())?))
}

fn call(p: &ProcessPtr, args: Vec<(&str, Value)>) -> JuizResult<Value> {
    p.lock()?.call(args.into())?.lock_as_value(|v| v.clone())
}

fn check(lang: &Lang) -> JuizResult<()> {
    crate::common::logger::init();
    System::new(conf(lang))?.setup()?.run_and_do_once(|system| {
        let decide = process(system, &format!("{}_decide", lang.prefix))?;
        let act = process(system, &format!("{}_act", lang.prefix))?;

        // 型参照: 戻り値は宣言どおり null が先頭の union、引数は null を除いた union
        let out = decide.lock()?.profile()?.output_schema.clone().expect("output_schema");
        out.validate()?;
        assert_eq!(out.name, "union { null, robot.nav.Relocalize, robot.nav.Hold }");
        assert_eq!(out.fingerprint, ACTION_OPT_FINGERPRINT);
        let arg = act.lock()?.profile()?.arguments[0]
            .schema
            .clone()
            .expect("schema of the argument action");
        assert_eq!(arg.name, "union { robot.nav.Relocalize, robot.nav.Hold }");
        assert_eq!(arg.fingerprint, ACTION_FINGERPRINT);

        // 値: 完全名を鍵にした 1 鍵のオブジェクト、null の枝は null
        assert!(call(&decide, vec![("distance", jvalue!(0.5))])?.is_null());
        assert_eq!(
            call(&decide, vec![("distance", jvalue!(3.0))])?,
            jvalue!({"robot.nav.Hold": {"reason": "near"}})
        );
        let r = call(&decide, vec![("distance", jvalue!(7.0))])?;
        assert_eq!(r["robot.nav.Relocalize"]["hint"]["position"]["x"], jvalue!(7.0), "{r}");

        // 引数: 枝のどれかで届く。別名の鍵も読む
        assert_eq!(
            call(&act, vec![("action", jvalue!({"robot.nav.Wait": {"reason": "w"}}))])?,
            jvalue!("Hold:w")
        );
        let hint = jvalue!({"position": {"x": 1.0, "y": 0.0}});
        assert_eq!(
            call(&act, vec![("action", jvalue!({"robot.nav.Relocalize": {"hint": hint}}))])?,
            jvalue!("Relocalize:map")
        );
        // 包んでいない値は型に合わない
        assert!(act.lock()?.call(vec![("action", jvalue!({"reason": "x"}))].into()).is_err());

        // 接続: case のない push は union のまま、case: robot.nav.Hold は Hold のときだけ中身が届く
        // 言語の Process は memo を持たないので、act の出力も記録用の Process に流して見る
        let rec = register_recorder(system, &format!("{}_union_rec", lang.prefix))?;
        let act_rec = register_recorder(system, &format!("{}_union_act_rec", lang.prefix))?;
        let mut cb = system.core_broker().lock_mut()?;
        cb.connection_create(&ConnectionManifest::new(
            ConnectionType::Push,
            act.identifier(),
            "v".to_owned(),
            act_rec.identifier(),
        ))?;
        cb.connection_create(&ConnectionManifest::new(
            ConnectionType::Push,
            decide.identifier(),
            "action".to_owned(),
            act.identifier(),
        ))?;
        cb.connection_create(
            &ConnectionManifest::new(
                ConnectionType::Push,
                decide.identifier(),
                "v".to_owned(),
                rec.identifier(),
            )
            .with_case(Some("robot.nav.Hold".to_owned())),
        )?;
        drop(cb);

        decide.lock_mut()?.p_apply("distance", jvalue!(3.0).into())?;
        decide.lock()?.execute()?;
        assert_eq!(output(&act_rec)?, Some(jvalue!("Hold:near")));
        assert_eq!(output(&rec)?, Some(jvalue!({"reason": "near"})));

        decide.lock_mut()?.p_apply("distance", jvalue!(7.0).into())?;
        decide.lock()?.execute()?;
        assert_eq!(output(&act_rec)?, Some(jvalue!("Relocalize:map")));
        // Relocalize は case に合わないので届かない
        assert_eq!(output(&rec)?, Some(jvalue!({"reason": "near"})));

        // null は値なし (どちらにも送らない)
        decide.lock_mut()?.p_apply("distance", jvalue!(0.5).into())?;
        assert!(decide.lock()?.execute()?.is_none_marked());
        assert_eq!(output(&act_rec)?, Some(jvalue!("Relocalize:map")));
        Ok(())
    })
}

#[test]
fn cpp_record_union() -> JuizResult<()> {
    check(&CPP)
}

#[test]
fn haskell_record_union() -> JuizResult<()> {
    if super::haskell::skip_without_haskell_examples() {
        return Ok(());
    }
    check(&HASKELL)
}

#[test]
fn zig_record_union() -> JuizResult<()> {
    if super::zig::skip_without_zig_examples() {
        return Ok(());
    }
    check(&ZIG)
}

#[test]
fn python_record_union() -> JuizResult<()> {
    check(&PYTHON)
}
