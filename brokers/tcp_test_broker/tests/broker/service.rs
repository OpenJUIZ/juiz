//! Process の口の確認 (docs/spec/broker-plugin-abi.md §17、ROS 2 ブローカー Step 8、issue #673)
//!
//! tcptest の `service_loopback` (§17.7) で、`to` の名前で取り込んだ Process を呼ぶと、`from` の Process に出した口を呼ぶ。
//!
//! - 取り込む: service_imports のサービスが、その名前と型の Process として System にでき、呼べる (§17.4 の取り込む)
//! - 出す: 後から作った Process が service_export でブローカーに渡り、消すと service_unexport される (§17.4 の出す)
//! - 失敗: 出した Process の失敗と、相手のいない呼び出しは、取り込んだ Process の呼び出しのエラーになる

use crate::common::*;
use juiz_core::env_logger;
use juiz_core::prelude::*;
use juiz_sdk::process_identifier::ProcessIdentifier;
use juiz_sdk::types::{DataType, TypeSchema};

const SERVICE_PORT: i64 = 5451;

fn setup() {
    let _ = env_logger::try_init();
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(TCPTEST.register);
}

fn long() -> TypeSchema {
    TypeSchema::from_data_type(&DataType::Long).unwrap()
}

fn add(args: CapsuleMap) -> JuizResult<Capsule> {
    let a = args.get("a")?.lock_as_value(|v| v.as_i64().unwrap_or(0))?;
    let b = args.get("b")?.lock_as_value(|v| v.as_i64().unwrap_or(0))?;
    if b < 0 {
        return Err(juiz_sdk::anyhow::anyhow!("b must not be negative ({b})"));
    }
    Ok(jvalue!(a + b).into())
}

fn find(system: &System, name: &str) -> JuizResult<ProcessIdentifier> {
    Ok(system
        .core_broker()
        .lock()?
        .process_list(false, None)?
        .into_iter()
        .find(|id| id.name == name)
        .unwrap_or_else(|| panic!("process {name} not found")))
}

fn call(system: &System, id: &ProcessIdentifier, args: Value) -> JuizResult<Value> {
    let args: CapsuleMap = args.try_into()?;
    system.core_broker().lock()?.process_call(id, args)?.lock_as_value(|v| v.clone())
}

#[test]
fn import_export_and_call() -> JuizResult<()> {
    setup();
    let long_schema = serde_json::to_value(long())?;
    System::new(jvalue!({
        "name": "tcptest_service_loopback",
        "option": { "http_broker": { "start": false } },
        "brokers": [ {
            "type_name": "tcptest", "host": "127.0.0.1", "port": SERVICE_PORT,
            "service_loopback": {
                "from": "math/add0", "to": "remote/add", "type_name": "ts_remote_add",
                "arguments": [
                    { "name": "a", "schema": long_schema, "default": 0 },
                    { "name": "b", "schema": long_schema, "default": 10 }
                ],
                "output_schema": long_schema
            }
        } ]
    }))?
    .setup()?
    .run_and_do_once(|system| {
        // 取り込んだサービスは Process になっている。型は一覧のとおり、language はブローカーの種類名
        let remote = find(system, "add")?;
        assert_eq!(remote.namespace, "remote");
        assert_eq!(remote.type_name, "ts_remote_add");
        {
            let cb = system.core_broker().lock()?;
            let p = cb.worker().store().processes.get(&remote.to_string())?.clone();
            let m = p.lock()?.profile()?.into_manifest();
            assert_eq!(m.arguments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
            assert_eq!(m.arguments[1].default, jvalue!(10));
            assert!(m.arguments[0].schema.is_some());
            assert_eq!(m.output_schema.as_ref().map(|s| s.name.clone()), Some("long".to_owned()));
            assert_eq!(m.language, "tcptest");
        }

        // まだ出していないので、呼ぶと相手がいないエラー
        let e = call(system, &remote, jvalue!({ "a": 1, "b": 2 })).expect_err("add0 is not exported yet");
        assert!(format!("{e:#}").contains("is not exported"), "{e:#}");

        // 後から作った Process がブローカーに渡り、出される
        {
            let mut cb = system.core_broker().lock_mut()?;
            let manifest = ProcessManifest::new("ts_add")
                .use_memo(false)
                .add_typed_arg("a", "", long(), jvalue!(0))?
                .add_typed_arg("b", "", long(), jvalue!(0))?
                .set_output_schema(Some(long()))?;
            let pf = process_factory_create(manifest, add)?;
            cb.worker_mut().store_mut().processes.register_factory("ts_add", pf)?;
            cb.worker_mut()
                .create_process_ref(&ProcessManifest::new("ts_add").name("add0").namespace("math").use_memo(false))?;
        }
        assert!(tcp_test_broker::exported_processes().contains(&"math/add0".to_owned()));
        // 取り込んだ Process は同じブローカーに出さない
        assert!(!tcp_test_broker::exported_processes().contains(&"remote/add".to_owned()));

        // 取り込んだ Process を呼ぶと、出した Process が呼ばれる (MessagePack で往復する)
        assert_eq!(call(system, &remote, jvalue!({ "a": 1, "b": 2 }))?, jvalue!(3));
        // 省いた引数は取り込んだ Process の既定値 (b = 10)
        assert_eq!(call(system, &remote, jvalue!({ "a": 1 }))?, jvalue!(11));

        // 出した Process の失敗は、取り込んだ Process の呼び出しのエラーになる (文が届く)
        let e = call(system, &remote, jvalue!({ "a": 1, "b": -1 })).expect_err("add0 fails");
        assert!(format!("{e:#}").contains("b must not be negative"), "{e:#}");

        // 消すと出すのをやめる
        let add0 = find(system, "add0")?;
        system.core_broker().lock_mut()?.worker_mut().destroy_process_ref(&add0)?;
        assert!(!tcp_test_broker::exported_processes().contains(&"math/add0".to_owned()));
        let e = call(system, &remote, jvalue!({ "a": 1, "b": 2 })).expect_err("add0 is gone");
        assert!(format!("{e:#}").contains("is not exported"), "{e:#}");
        Ok(())
    })
}
