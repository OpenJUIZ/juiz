//! 条件付きデータフローのサンプル (issue #648) で使う conf の書き方
//!
//! - `connections` の source / destination に `container_name` を書くと、ContainerProcess を名前でつなげる
//!   (ecs の bind と同じ書き方)
//! - TimerEC は組み込みなので、ec_factories に書かなくても使える
use juiz_core::prelude::*;
use juiz_sdk::process_identifier::ProcessIdentifier;

fn manifest() -> Value {
    jvalue!({
        "name": "conf_container_connection_test",
        "option": { "http_broker": { "start": false } },
        "plugins": {
            "process_factories": {
                "increment_process": { "path": "../target/debug" }
            },
            "container_factories": {
                "example_container": {
                    "path": "../target/debug",
                    "processes": {
                        "example_container_increment": { "path": "../target/debug" },
                        "example_container_get": { "path": "../target/debug" }
                    }
                }
            }
        },
        "processes": [
            { "type_name": "increment_process", "name": "inc0" },
            { "type_name": "increment_process", "name": "inc1" }
        ],
        "containers": [
            {
                "type_name": "example_container", "name": "container0", "initial_value": 100,
                "processes": [
                    { "type_name": "example_container_increment", "name": "increment0" },
                    { "type_name": "example_container_get", "name": "get0" }
                ]
            }
        ],
        "connections": [
            {
                "connection_type": "Push",
                "source": { "name": "inc0", "type_name": "increment_process" },
                "destination": { "name": "increment0", "type_name": "example_container_increment", "container_name": "container0" },
                "arg_name": "arg1"
            },
            {
                "connection_type": "Push",
                "source": { "name": "increment0", "type_name": "example_container_increment", "container_name": "container0" },
                "destination": { "name": "inc1", "type_name": "increment_process" },
                "arg_name": "arg1"
            }
        ],
        "ecs": [
            { "type_name": "TimerEC", "rate": 10.0, "name": "timer0", "auto_start": false }
        ]
    })
}

fn process(system: &System, id: &str) -> JuizResult<ProcessPtr> {
    let id: ProcessIdentifier = id.try_into()?;
    let cb = system.core_broker().lock()?;
    let store = cb.worker().store();
    store
        .processes
        .get(&id.to_string())
        .or_else(|_| store.container_processes.get(&id.to_string()))
        .cloned()
}

fn int_of(c: CapsulePtr) -> i64 {
    c.lock_as_value(|v| v.as_i64().unwrap_or_else(|| panic!("not an integer: {v}")))
        .unwrap()
}

#[test]
fn connections_accept_container_name_and_timer_ec_is_builtin() -> JuizResult<()> {
    crate::common::logger::init();
    System::new(manifest())?.setup()?.run_and_do_once(|system| {
        // inc0 (4 + 1) を実行すると increment0 へ push する (100 + 5)
        let inc0 = process(system, "core://core/process/inc0::increment_process")?;
        inc0.lock_mut()?.p_apply("arg1", jvalue!(4).into())?;
        assert_eq!(int_of(inc0.lock()?.execute()?), 5);
        let get0 = process(
            system,
            "core://core/container_process/get0::example_container_get:container0",
        )?;
        assert_eq!(int_of(get0.lock()?.call(CapsuleMap::new())?), 105);
        // increment0 を実行すると (push で届いた 5 を足して 110)、inc1 の arg1 へ push する
        let increment0 = process(
            system,
            "core://core/container_process/increment0::example_container_increment:container0",
        )?;
        assert_eq!(int_of(increment0.lock()?.execute()?), 110);
        let inc1 = process(system, "core://core/process/inc1::increment_process")?;
        let prof = serde_json::to_value(inc1.lock()?.profile()?)?;
        assert_eq!(prof["arguments"][0]["value"], jvalue!(110), "{prof}");

        // 組み込みの TimerEC
        let prof = system
            .core_broker()
            .lock()?
            .ec_profile(&"core://core/execution_context/timer0::TimerEC".to_owned())?;
        assert_eq!(prof["rate"], jvalue!(10.0), "{prof}");
        Ok(())
    })
}
