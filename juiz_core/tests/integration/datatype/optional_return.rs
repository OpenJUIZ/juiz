//! C++・Haskell・Zig の戻り値 `T?` の値なし (docs/spec/conditional-dataflow.md §4・§8、issue #648)
//!
//! 各言語の typed component の `<言語>_pose_far(pose: Pose2D, threshold: double) -> Pose2D?` を使う
//! (x が threshold 未満なら値なし)。
//!
//! - C++ `returns<std::optional<Pose2D>>()`・Haskell `Maybe Pose2D`・Zig `?Pose2D` で manifest の output_schema が
//!   `robot.geometry.Pose2D?` になり、Pose2D の `T?` と指紋が一致する
//! - 値なしを返すと、push は送らず、`last_output_none` が立つ。`call` は null を返す
//!
//! C++ の例は scripts/test.sh でビルドされている前提。Haskell・Zig は無ければ飛ばす (datatype/haskell.rs・zig.rs と同じ)。

use juiz_core::prelude::*;
use juiz_sdk::{
    connections::ConnectionManifest, process_identifier::ProcessIdentifier, types::TypeSchema,
};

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

fn conf(lang: &Lang) -> Value {
    let mut components = serde_json::Map::new();
    components.insert(
        lang.component.to_owned(),
        jvalue!({ "language": lang.language, "path": lang.path }),
    );
    let processes: Vec<Value> = ["pose_far", "pose_move"]
        .iter()
        .map(|p| {
            let t = format!("{}_{p}", lang.prefix);
            jvalue!({ "type_name": t, "name": format!("{t}0"), "use_memo": true })
        })
        .collect();
    jvalue!({
        "name": format!("{}_optional_return_test", lang.prefix),
        "option": { "http_broker": { "start": false } },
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
    let type_name = "optional_return_recorder";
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

fn x_of(v: &Value) -> f64 {
    v["position"]["x"].as_f64().expect("position.x")
}

fn recorded_x(p: &ProcessPtr) -> JuizResult<Option<f64>> {
    let out = p.lock()?.get_output();
    if out.is_empty()? {
        return Ok(None);
    }
    Ok(Some(out.lock_as_value(|v| x_of(v))?))
}

fn pose(x: f64) -> Value {
    jvalue!({ "position": { "x": x, "y": 0.0 }, "theta": 0.0, "frame": "map" })
}

fn check(lang: &Lang) -> JuizResult<()> {
    crate::common::logger::init();
    System::new(conf(lang))?.setup()?.run_and_do_once(|system| {
        let far_t = format!("{}_pose_far", lang.prefix);
        let far = process(system, &far_t)?;

        // output_schema は Pose2D? (Pose2D の型参照の avro と null の union)
        let out = far
            .lock()?
            .profile()?
            .output_schema
            .clone()
            .expect("output_schema");
        out.validate()?;
        assert_eq!(out.name, "robot.geometry.Pose2D?");
        let pose2d = process(system, &format!("{}_pose_move", lang.prefix))?
            .lock()?
            .profile()?
            .output_schema
            .clone()
            .expect("output_schema of pose_move");
        assert_eq!(out, TypeSchema::from_avro(&jvalue!(["null", pose2d.avro]))?);

        // call は値をそのまま返す (値なしの印は付けない)
        let r = far
            .lock()?
            .call(vec![("pose", pose(2.0)), ("threshold", jvalue!(1.0))].into())?;
        assert_eq!(r.lock_as_value(|v| x_of(v))?, 2.0);
        let r = far
            .lock()?
            .call(vec![("pose", pose(0.5)), ("threshold", jvalue!(1.0))].into())?;
        assert!(r.lock_as_value(|v| v.is_null())?);

        // push: 値があれば送り、値なしなら送らない
        let rec = register_recorder(system, &format!("{}_rec", lang.prefix))?;
        let manifest = ConnectionManifest::new(
            ConnectionType::Push,
            far.identifier(),
            "v".to_owned(),
            rec.identifier(),
        );
        system
            .core_broker()
            .lock_mut()?
            .connection_create(&manifest)?;

        far.lock_mut()?.p_apply("pose", pose(3.0).into())?;
        far.lock()?.execute()?;
        assert_eq!(recorded_x(&rec)?, Some(3.0));
        assert!(!far.lock()?.profile()?.last_output_none);

        far.lock_mut()?.p_apply("pose", pose(0.0).into())?;
        assert!(far.lock()?.execute()?.is_none_marked());
        assert!(far.lock()?.profile()?.last_output_none);
        assert_eq!(recorded_x(&rec)?, Some(3.0));
        Ok(())
    })
}

#[test]
fn cpp_optional_return_is_none() -> JuizResult<()> {
    check(&CPP)
}

#[test]
fn haskell_optional_return_is_none() -> JuizResult<()> {
    if super::haskell::skip_without_haskell_examples() {
        return Ok(());
    }
    check(&HASKELL)
}

#[test]
fn zig_optional_return_is_none() -> JuizResult<()> {
    if super::zig::skip_without_zig_examples() {
        return Ok(());
    }
    check(&ZIG)
}
