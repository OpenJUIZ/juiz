//! Topic の口の確認 (docs/spec/broker-plugin-abi.md §16、issue #667)
//!
//! tcptest の `topic_loopback` (§16.7) で、`from` の Topic に書かれた値を `to` の Topic の取り込みとして返す。
//!
//! - 出す: この System の Process が publish する Topic に topic_publish が呼ばれ、値が topic_write で渡る。
//!   型の無い Process の後に型付きの Process が来たら、型付きで呼び直す (§16.4 の出すの 1)
//! - 取り込む: topic_imports の Topic が作られ、型の登録所に `topic:<名前>` で載る (§16.6)。
//!   互換でない subscribe 側はつながらない (§16.4 の取り込むの 2)
//! - 書き戻さない: 取り込んだ値を、取り込んだブローカーへ書かない (from と to が同じでも回り続けない)
//! - 読み直す: 起動の後に一覧に足された Topic を、プラグインの知らせ (§16.10) で取り込む
//! - 画像: 画像の値は本体 (encoding 2、§16.11) で渡り、画像のまま取り込まれる

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::common::*;
use juiz_core::env_logger;
use juiz_core::prelude::*;
use juiz_sdk::manifests::TopicManifest;
use juiz_sdk::types::{DataType, RecordField, RecordType, TypeSchema};

const LOOPBACK_PORT: i64 = 5447;
const ECHO_PORT: i64 = 5448;
const LATE_PORT: i64 = 5449;
const IMAGE_PORT: i64 = 5450;

fn setup() {
    let _ = env_logger::try_init();
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(TCPTEST.register);
}

fn pose2d() -> TypeSchema {
    TypeSchema::from_data_type(&DataType::Record(
        RecordType::new("robot.geometry", "Pose2D")
            .field(RecordField::new("x", DataType::Double))
            .field(RecordField::new("y", DataType::Double)),
    ))
    .unwrap()
}

/// 既定値の無いフィールドを足した Pose2D (pose2d の値を読めない)
fn pose2d_strict() -> TypeSchema {
    TypeSchema::from_data_type(&DataType::Record(
        RecordType::new("robot.geometry", "Pose2D")
            .field(RecordField::new("x", DataType::Double))
            .field(RecordField::new("frame", DataType::String)),
    ))
    .unwrap()
}

static RECEIVED_IN: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static RECEIVED_ECHO: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static RECEIVED_LATE: Mutex<Vec<Value>> = Mutex::new(Vec::new());

fn make_pose(args: CapsuleMap) -> JuizResult<Capsule> {
    let x = args.get("x")?.lock_as_value(|v| v.as_f64().unwrap_or(0.0))?;
    Ok(jvalue!({ "x": x, "y": 2.0 }).into())
}

fn record_in(args: CapsuleMap) -> JuizResult<Capsule> {
    let v = args.get("pose")?.lock_as_value(|v| v.clone())?;
    RECEIVED_IN.lock().unwrap().push(v);
    Ok(jvalue!(null).into())
}

fn record_echo(args: CapsuleMap) -> JuizResult<Capsule> {
    let v = args.get("pose")?.lock_as_value(|v| v.clone())?;
    RECEIVED_ECHO.lock().unwrap().push(v);
    Ok(jvalue!(null).into())
}

fn record_late(args: CapsuleMap) -> JuizResult<Capsule> {
    let v = args.get("pose")?.lock_as_value(|v| v.clone())?;
    RECEIVED_LATE.lock().unwrap().push(v);
    Ok(jvalue!(null).into())
}

fn register(system: &System, factories: Vec<(ProcessManifest, fn(CapsuleMap) -> JuizResult<Capsule>)>) -> JuizResult<()> {
    let mut cb = system.core_broker().lock_mut()?;
    for (manifest, function) in factories {
        let type_name = manifest.type_name.clone();
        let pf = process_factory_create(manifest, function)?;
        cb.worker_mut().store_mut().processes.register_factory(&type_name, pf)?;
    }
    Ok(())
}

fn create(system: &System, type_name: &str, name: &str) -> JuizResult<ProcessPtr> {
    system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .create_process_ref(&ProcessManifest::new(type_name).name(name).use_memo(false))
}

fn publish(system: &System, p: &ProcessPtr, topic: &str) -> JuizResult<()> {
    system.core_broker().lock_mut()?.worker_mut().process_publish_topic(p.clone(), TopicManifest::new(topic))
}

fn subscribe(system: &System, p: &ProcessPtr, topic: &str) -> JuizResult<()> {
    system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .process_subscribe_topic(p.clone(), &"pose".to_owned(), TopicManifest::new(topic))
}

fn wait_for(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 出す・取り込む・型の登録所・取り込みの型検査
#[test]
fn publish_and_import() -> JuizResult<()> {
    setup();
    let schema = serde_json::to_value(pose2d())?;
    System::new(jvalue!({
        "name": "tcptest_topic_loopback",
        "option": { "http_broker": { "start": false } },
        "brokers": [ {
            "type_name": "tcptest", "host": "127.0.0.1", "port": LOOPBACK_PORT,
            "topic_loopback": { "from": "robot1/out", "to": "robot1/in", "schema": schema }
        } ]
    }))?
    .setup()?
    .run_and_do_once(|system| {
        // 取り込む Topic は起動のときに作られ、型が型の登録所に載る (§16.6)
        {
            let cb = system.core_broker().lock()?;
            assert!(cb.worker().store().topics.contains_key("robot1/in"));
            let types = cb.type_list()?;
            let pose = types.iter().find(|t| t.name == "robot.geometry.Pose2D").expect("Pose2D is registered");
            assert_eq!(pose.used_by, vec!["topic:robot1/in".to_owned()]);
        }

        register(
            system,
            vec![
                (ProcessManifest::new("tt_make_pose").use_memo(false).add_float_arg("x", "", 0.0).set_output_schema(Some(pose2d()))?, make_pose),
                (ProcessManifest::new("tt_make_untyped").use_memo(false).add_float_arg("x", "", 0.0), make_pose),
                (ProcessManifest::new("tt_record").use_memo(false).add_typed_arg("pose", "", pose2d(), jvalue!({"x": 0.0, "y": 0.0}))?, record_in),
                (ProcessManifest::new("tt_record_strict").use_memo(false).add_typed_arg("pose", "", pose2d_strict(), Value::Null)?, record_in),
            ],
        )?;
        // 型の無い Process が先に publish すると型無しで呼び、型付きの Process が来たら型付きで呼び直す (§16.4)
        let published = tcp_test_broker::loopback_published().len();
        let untyped = create(system, "tt_make_untyped", "untyped0")?;
        publish(system, &untyped, "robot1/out")?;
        let talker = create(system, "tt_make_pose", "talker0")?;
        publish(system, &talker, "robot1/out")?;
        let talker2 = create(system, "tt_make_pose", "talker1")?;
        publish(system, &talker2, "robot1/out")?;
        assert_eq!(
            tcp_test_broker::loopback_published()[published..],
            [None, Some("robot.geometry.Pose2D".to_owned())]
        );
        let out = system.core_broker().lock()?.worker().store().topics.get("robot1/out").cloned().unwrap();
        assert_eq!(out.num_external_writers()?, 1);

        // 取り込んだ Topic に、互換でない subscribe 側はつながらない
        let strict = create(system, "tt_record_strict", "strict0")?;
        let e = subscribe(system, &strict, "robot1/in").expect_err("Pose2D (strict) can not read Pose2D");
        assert!(matches!(e.downcast_ref::<JuizError>(), Some(JuizError::TypeIncompatibleError { .. })), "{e:#}");
        let listener = create(system, "tt_record", "listener0")?;
        subscribe(system, &listener, "robot1/in")?;

        // 出した値が取り込みとして返ってくる (MessagePack で往復する)
        let written = tcp_test_broker::loopback_written_to("robot1/out");
        talker.lock_mut()?.p_apply("x", jvalue!(1.5).into())?;
        talker.lock()?.execute()?;
        wait_for("the imported value", || !RECEIVED_IN.lock().unwrap().is_empty());
        assert_eq!(RECEIVED_IN.lock().unwrap().clone(), vec![jvalue!({ "x": 1.5, "y": 2.0 })]);
        assert_eq!(tcp_test_broker::loopback_written_to("robot1/out"), written + 1);
        Ok(())
    })
}

/// 取り込んだ値は、取り込んだブローカーへ書き戻さない。from と to が同じでも回り続けない (§16.4 の出すの 2)
#[test]
fn imported_values_are_not_written_back() -> JuizResult<()> {
    setup();
    System::new(jvalue!({
        "name": "tcptest_topic_echo",
        "option": { "http_broker": { "start": false } },
        "brokers": [ {
            "type_name": "tcptest", "host": "127.0.0.1", "port": ECHO_PORT,
            "topic_loopback": { "from": "echo", "to": "echo" }
        } ]
    }))?
    .setup()?
    .run_and_do_once(|system| {
        register(
            system,
            vec![
                (ProcessManifest::new("te_make").use_memo(false).add_float_arg("x", "", 0.0), make_pose),
                (ProcessManifest::new("te_record").use_memo(false).add_object_arg("pose", "", jvalue!({})), record_echo),
            ],
        )?;
        let talker = create(system, "te_make", "talker0")?;
        publish(system, &talker, "echo")?;
        let listener = create(system, "te_record", "listener0")?;
        subscribe(system, &listener, "echo")?;

        let written = tcp_test_broker::loopback_written_to("echo");
        talker.lock_mut()?.p_apply("x", jvalue!(3.0).into())?;
        talker.lock()?.execute()?;
        // この System の値と、取り込んだ値の 2 つが届く
        wait_for("the local and imported values", || RECEIVED_ECHO.lock().unwrap().len() >= 2);
        std::thread::sleep(Duration::from_millis(300));
        let got = RECEIVED_ECHO.lock().unwrap().clone();
        assert_eq!(got, vec![jvalue!({ "x": 3.0, "y": 2.0 }); 2]);
        // 書いたのは Process の値の 1 回だけ
        assert_eq!(tcp_test_broker::loopback_written_to("echo"), written + 1);
        Ok(())
    })
}

/// 起動の後に一覧に足された Topic は、プラグインの知らせ (topic_imports_changed、§16.10) で取り込まれる。
/// 先にあった subscribe 側にも届き、型の登録所にも載る
#[test]
fn topics_added_later_are_imported() -> JuizResult<()> {
    setup();
    let schema = serde_json::to_value(pose2d())?;
    System::new(jvalue!({
        "name": "tcptest_topic_late",
        "option": { "http_broker": { "start": false } },
        "brokers": [ {
            "type_name": "tcptest", "host": "127.0.0.1", "port": LATE_PORT,
            "topic_loopback": { "from": "late/out", "to": "late/in", "schema": schema, "delay_ms": 500 }
        } ]
    }))?
    .setup()?
    .run_and_do_once(|system| {
        register(
            system,
            vec![
                (ProcessManifest::new("tl_make").use_memo(false).add_float_arg("x", "", 0.0).set_output_schema(Some(pose2d()))?, make_pose),
                (ProcessManifest::new("tl_record").use_memo(false).add_typed_arg("pose", "", pose2d(), jvalue!({"x": 0.0, "y": 0.0}))?, record_late),
            ],
        )?;
        // 起動の時点では一覧に無いので、Topic はまだ取り込まれていない (型の登録所に載らない)
        assert!(!system.core_broker().lock()?.type_list()?.iter().any(|t| t.used_by.contains(&"topic:late/in".to_owned())));
        let listener = create(system, "tl_record", "listener0")?;
        subscribe(system, &listener, "late/in")?;
        let talker = create(system, "tl_make", "talker0")?;
        publish(system, &talker, "late/out")?;

        wait_for("the late import", || {
            system
                .core_broker()
                .lock()
                .ok()
                .and_then(|cb| cb.type_list().ok())
                .is_some_and(|l| l.iter().any(|t| t.used_by.contains(&"topic:late/in".to_owned())))
        });
        talker.lock_mut()?.p_apply("x", jvalue!(4.5).into())?;
        talker.lock()?.execute()?;
        wait_for("the value of the late import", || !RECEIVED_LATE.lock().unwrap().is_empty());
        assert_eq!(RECEIVED_LATE.lock().unwrap().clone(), vec![jvalue!({ "x": 4.5, "y": 2.0 })]);
        Ok(())
    })
}

static RECEIVED_IMAGE: Mutex<Vec<(u32, u32, Vec<u8>)>> = Mutex::new(Vec::new());

fn make_image(args: CapsuleMap) -> JuizResult<Capsule> {
    let v = args.get("v")?.lock_as_value(|v| v.as_i64().unwrap_or(0))? as u8;
    let img = image::RgbImage::from_fn(3, 2, |x, y| image::Rgb([v, x as u8, y as u8]));
    Ok(Capsule::from(image::DynamicImage::ImageRgb8(img)))
}

fn record_image(args: CapsuleMap) -> JuizResult<Capsule> {
    let got = args.get("img")?.lock_as_image(|img| (img.width(), img.height(), img.to_rgb8().into_raw()))?;
    RECEIVED_IMAGE.lock().unwrap().push(got);
    Ok(jvalue!(null).into())
}

/// 画像の値は本体 (§16.11) で書かれ、画像のまま取り込まれる (MessagePack にしない)
#[test]
fn images_go_as_bodies() -> JuizResult<()> {
    setup();
    let image_schema = TypeSchema::from_data_type(&DataType::Image)?;
    let schema = serde_json::to_value(&image_schema)?;
    System::new(jvalue!({
        "name": "tcptest_topic_image",
        "option": { "http_broker": { "start": false } },
        "brokers": [ {
            "type_name": "tcptest", "host": "127.0.0.1", "port": IMAGE_PORT,
            "topic_loopback": { "from": "cam/out", "to": "cam/in", "schema": schema }
        } ]
    }))?
    .setup()?
    .run_and_do_once(|system| {
        register(
            system,
            vec![
                (
                    ProcessManifest::new("ti_make").use_memo(false).add_int_arg("v", "", 0).set_output_schema(Some(image_schema.clone()))?,
                    make_image,
                ),
                (ProcessManifest::new("ti_record").use_memo(false).add_image_arg("img", ""), record_image),
            ],
        )?;
        let listener = create(system, "ti_record", "listener0")?;
        system
            .core_broker()
            .lock_mut()?
            .worker_mut()
            .process_subscribe_topic(listener.clone(), &"img".to_owned(), TopicManifest::new("cam/in"))?;
        let camera = create(system, "ti_make", "camera0")?;
        publish(system, &camera, "cam/out")?;
        assert_eq!(tcp_test_broker::loopback_published().last().cloned().flatten().as_deref(), Some("image"));

        let bodies = tcp_test_broker::loopback_bodies();
        camera.lock_mut()?.p_apply("v", jvalue!(200).into())?;
        camera.lock()?.execute()?;
        wait_for("the imported image", || !RECEIVED_IMAGE.lock().unwrap().is_empty());
        let got = RECEIVED_IMAGE.lock().unwrap().clone();
        let expected = image::RgbImage::from_fn(3, 2, |x, y| image::Rgb([200, x as u8, y as u8])).into_raw();
        assert_eq!(got, vec![(3, 2, expected)]);
        assert_eq!(tcp_test_broker::loopback_bodies(), bodies + 1);
        Ok(())
    })
}
