//! Python の `T | None` の値なし (docs/spec/conditional-dataflow.md §4・§8、issue #646)
//!
//! - `-> Pose2D | None` / `-> Optional[int]` で manifest の output_schema が `T?` になる (指紋は Rust で埋める)
//! - None を返すと値なしになり、push は送らず、pull は下流を短絡する
//! - 引数が `Pose2D | None` なら、None を受け取る

use std::path::Path;

use juiz_core::prelude::*;
use juiz_sdk::{
    connections::ConnectionManifest,
    process_identifier::ProcessIdentifier,
    types::{DataType, TypeSchema},
};

const PY_PROCESSES: [&str; 4] = [
    "py_maybe_pose",
    "py_maybe_int",
    "py_pose_x",
    "py_pose_x_opt",
];

fn conf() -> Value {
    let mut factories = serde_json::Map::new();
    for name in PY_PROCESSES {
        factories.insert(
            name.to_owned(),
            jvalue!({ "language": "python", "path": "python" }),
        );
    }
    // 同じ型のインスタンスを 2 つずつ作る (push 用と pull 用)
    let mut processes = Vec::new();
    for t in PY_PROCESSES {
        for i in 0..2 {
            processes
                .push(jvalue!({ "type_name": t, "name": format!("{t}{i}"), "use_memo": true }));
        }
    }
    jvalue!({
        "name": "python_none_test",
        "option": {
            "http_broker": { "start": false },
            // Python プラグインの位置からの相対パス (tests/python -> リポジトリルート)
            "pythonpath": ["../../../bindings/pyjuiz", "../../../bindings/pyjuiz/test/gen"]
        },
        "plugins": {
            "process_factories": factories,
            "components": { "py_none_component": { "language": "python", "path": "python" } }
        },
        "processes": processes,
        "containers": [
            { "type_name": "py_none_holder", "name": "holder0",
              "processes": [ { "type_name": "py_none_holder_far", "name": "far0" } ] }
        ],
    })
}

fn with_system(f: impl FnOnce(&mut System) -> JuizResult<()>) -> JuizResult<()> {
    crate::common::logger::init();
    System::new(conf())?
        .set_working_dir(Path::new("tests"))
        .setup()?
        .run_and_do_once(f)
}

fn py(system: &System, type_name: &str, i: usize) -> JuizResult<ProcessPtr> {
    let id: ProcessIdentifier =
        format!("core://core/process/{type_name}{i}::{type_name}").try_into()?;
    system
        .core_broker()
        .lock()?
        .worker()
        .store()
        .processes
        .get(&id.to_string())
        .cloned()
}

fn connect(
    system: &System,
    src: &ProcessPtr,
    dst: &ProcessPtr,
    arg: &str,
    t: ConnectionType,
) -> JuizResult<()> {
    let manifest = ConnectionManifest::new(t, src.identifier(), arg.to_owned(), dst.identifier());
    system
        .core_broker()
        .lock_mut()?
        .connection_create(&manifest)
        .map(|_| ())
}

fn float_of(c: CapsulePtr) -> f64 {
    c.lock_as_value(|v| v.as_f64().expect("not a number"))
        .unwrap()
}

fn output_of(p: &ProcessPtr) -> JuizResult<Option<f64>> {
    let out = p.lock()?.get_output();
    if out.is_empty()? {
        return Ok(None);
    }
    Ok(Some(out.lock_as_value(|v| v.as_f64().unwrap())?))
}

fn set_x(p: &ProcessPtr, x: Value) -> JuizResult<()> {
    p.lock_mut()?.p_apply("x", x.into())?;
    Ok(())
}

/// `T | None` と `Optional[T]` の戻り値・引数は `T?` の型参照になり、指紋が Rust の型と一致する
#[test]
fn python_optional_has_type_schema() -> JuizResult<()> {
    with_system(|system| {
        let maybe = py(system, "py_maybe_pose", 0)?.lock()?.profile()?;
        let out = maybe.output_schema.clone().expect("output_schema");
        out.validate()?;
        assert_eq!(out.name, "robot.geometry.Pose2D?");

        let opt = py(system, "py_pose_x_opt", 0)?.lock()?.profile()?;
        let arg = opt.arguments[0].schema.clone().expect("schema");
        assert_eq!(arg.fingerprint, out.fingerprint);
        assert_eq!(opt.arguments[0].default, Value::Null);

        let int = py(system, "py_maybe_int", 0)?.lock()?.profile()?;
        assert_eq!(
            int.output_schema.clone().expect("output_schema"),
            TypeSchema::from_data_type(&DataType::optional(DataType::Long)).unwrap()
        );
        Ok(())
    })
}

/// Rust の記録係 (引数 v をそのまま返す、memo あり) を登録してインスタンスを作る。
/// Python の Process は memo を持たない (use_memo: false) ので、下流の出力はこれで見る
fn register_recorder(system: &System, name: &str) -> JuizResult<ProcessPtr> {
    fn echo(args: CapsuleMap) -> JuizResult<Capsule> {
        Ok(args.get("v")?.lock_as_value(|v| v.clone())?.into())
    }
    let type_name = "none_recorder";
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

/// None を返すと値なし。push は送らず、pull は短絡する。受け手が `Pose2D | None` なら None で呼ぶ
#[test]
fn python_none_stops_push_and_short_circuits_pull() -> JuizResult<()> {
    with_system(|system| {
        let src = py(system, "py_maybe_pose", 0)?;
        // push: src -> py_pose_x0 -> rec_push、src -> py_pose_x_opt0 -> rec_push_opt
        let pushed = py(system, "py_pose_x", 0)?;
        let pushed_opt = py(system, "py_pose_x_opt", 0)?;
        let rec_push = register_recorder(system, "rec_push")?;
        let rec_push_opt = register_recorder(system, "rec_push_opt")?;
        connect(system, &src, &pushed, "pose", ConnectionType::Push)?;
        connect(system, &src, &pushed_opt, "pose", ConnectionType::Push)?;
        connect(system, &pushed, &rec_push, "v", ConnectionType::Push)?;
        connect(
            system,
            &pushed_opt,
            &rec_push_opt,
            "v",
            ConnectionType::Push,
        )?;
        // pull: rec_pull <- py_pose_x1 <- src、rec_pull_opt <- py_pose_x_opt1 <- src
        let pulled = py(system, "py_pose_x", 1)?;
        let pulled_opt = py(system, "py_pose_x_opt", 1)?;
        let rec_pull = register_recorder(system, "rec_pull")?;
        let rec_pull_opt = register_recorder(system, "rec_pull_opt")?;
        connect(system, &src, &pulled, "pose", ConnectionType::Pull)?;
        connect(system, &src, &pulled_opt, "pose", ConnectionType::Pull)?;
        connect(system, &pulled, &rec_pull, "v", ConnectionType::Pull)?;
        connect(
            system,
            &pulled_opt,
            &rec_pull_opt,
            "v",
            ConnectionType::Pull,
        )?;

        set_x(&src, jvalue!(2.5))?;
        src.lock()?.execute()?;
        assert_eq!(output_of(&rec_push)?, Some(2.5));
        assert_eq!(output_of(&rec_push_opt)?, Some(2.5));
        assert_eq!(float_of(rec_pull.lock()?.execute()?), 2.5);
        assert_eq!(float_of(rec_pull_opt.lock()?.execute()?), 2.5);

        set_x(&src, jvalue!(-1.0))?;
        // py_pose_x は None で呼ばれると assert で失敗するので、成功すれば呼ばれていない
        assert!(src.lock()?.execute()?.is_none_marked());
        assert!(src.lock()?.profile()?.last_output_none);
        assert_eq!(output_of(&rec_push)?, Some(2.5));
        assert_eq!(output_of(&rec_push_opt)?, Some(-100.0));

        // 短絡は py_pose_x1 から rec_pull へ伝わる。rec_pull の memo は前の値のまま
        assert!(rec_pull.lock()?.execute()?.is_none_marked());
        assert_eq!(output_of(&rec_pull)?, Some(2.5));
        assert!(pulled.lock()?.profile()?.last_output_none);
        assert_eq!(float_of(rec_pull_opt.lock()?.execute()?), -100.0);
        Ok(())
    })
}

/// 基本型の `Optional[int]` も同じ (受け手は Rust の型なしの引数ではなく、もう一つの Python の Process)
#[test]
fn python_optional_int_none_is_none() -> JuizResult<()> {
    with_system(|system| {
        let src = py(system, "py_maybe_int", 0)?;
        set_x(&src, jvalue!(3))?;
        assert_eq!(
            src.lock()?.execute()?.lock_as_value(|v| v.as_i64())?,
            Some(30)
        );
        set_x(&src, jvalue!(-3))?;
        assert!(src.lock()?.execute()?.is_none_marked());
        // call では印を付けない
        let r = src.lock()?.call(vec![("x", jvalue!(-3))].into())?;
        assert!(r.is_null() && !r.is_none_marked());
        Ok(())
    })
}

/// Python の Component の `T | None` も `T?` の型参照になる。Component の pythonpath はファイルのディレクトリからの相対 (#648)
#[test]
fn python_component_optional_has_type_schema() -> JuizResult<()> {
    with_system(|system| {
        let id: ProcessIdentifier =
            "core://core/container_process/far0::py_none_holder_far:holder0".try_into()?;
        let far = system
            .core_broker()
            .lock()?
            .worker()
            .store()
            .container_processes
            .get(&id.to_string())
            .cloned()?;
        let prof = far.lock()?.profile()?;
        let out = prof.output_schema.clone().expect("output_schema");
        out.validate()?;
        assert_eq!(out.name, "robot.geometry.Pose2D?");
        let arg = prof.arguments.iter().find(|a| a.name == "correction").unwrap();
        assert_eq!(arg.schema.clone().expect("schema").fingerprint, out.fingerprint);

        // 値なしは null として返る (call)
        let r = far.lock()?.call(vec![("x", jvalue!(0.5)), ("correction", jvalue!(null))].into())?;
        assert!(r.lock_as_value(|v| v.is_null())?);
        let r = far.lock()?.call(vec![("x", jvalue!(2.0)), ("correction", jvalue!(null))].into())?;
        assert_eq!(r.lock_as_value(|v| v["position"]["x"].as_f64())?, Some(2.0));
        Ok(())
    })
}
