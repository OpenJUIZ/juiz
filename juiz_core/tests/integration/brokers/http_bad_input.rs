//! 壊れた要求を HTTP で送っても、サーバーが panic せずにエラーの応答を返すこと (issue #745)
//!
//! 以前は system/add_mastersystem の profile が欠けていると HTTP ルーターの中で、
//! system/add_subsystem の UUID が UUID の形でないと CoreBroker の中で panic していた。
//! 送り元が IPv6 のときのブローカー名の書き換えは、単体テスト (brokers::crud::master_broker_name) で確かめる。

use juiz_core::prelude::*;
use juiz_core::testing::SystemTestExt;
use reqwest::blocking::Client;

/// HTTP のクライアントと、つなぐ先のポート
struct Http {
    client: Client,
    port: u16,
}

impl Http {
    fn url(&self, path: &str) -> String {
        format!("http://localhost:{}{path}", self.port)
    }
}

fn system_manifest() -> Value {
    jvalue!({
        "name": "http_bad_input_test",
        "option": {
            "http_broker": { "start": true, "port": 0 },
        },
    })
}

/// エラーの応答 (500) で、本体の message に `expected` が含まれる
fn patch_expect_error(c: &Http, path: &str, body: Value, expected: &str) -> JuizResult<()> {
    let res = c.client.patch(c.url(path)).json(&body).send()?;
    assert_eq!(res.status(), reqwest::StatusCode::INTERNAL_SERVER_ERROR, "{path} {body}");
    let body: Value = res.json()?;
    let message = body["message"].as_str().expect("message");
    assert!(message.contains(expected), "{message}");
    Ok(())
}

/// サーバーが生きていて、ふつうの要求に答える
fn assert_alive(c: &Http) -> JuizResult<()> {
    let res = c.client.get(c.url("/api/system/uuid")).send()?;
    assert!(res.status().is_success(), "{:?}", res.status());
    Ok(())
}

#[test]
fn http_bad_requests_return_errors_without_panic() -> JuizResult<()> {
    crate::common::logger::init();
    System::new(system_manifest())?
        .setup()?
        .run_and_do_once(|system| {
            let port = system.http_port()?;
            let own = format!("localhost:{port}");
            let c = Http {
                client: Client::builder()
                    .timeout(std::time::Duration::from_secs(10))
                    .build()?,
                port,
            };
            let mastersystem = "/api/system/add_mastersystem";
            // 引数 profile が無い
            patch_expect_error(&c, mastersystem, jvalue!({}), "'profile'")?;
            // profile が object でない・subsystem が無い・broker_name が無い・ポートが無い
            patch_expect_error(&c, mastersystem, jvalue!({"profile": 1}), "profile.subsystem")?;
            patch_expect_error(&c, mastersystem, jvalue!({"profile": {}}), "profile.subsystem")?;
            patch_expect_error(
                &c,
                mastersystem,
                jvalue!({"profile": {"subsystem": {"uuid": "x"}}}),
                "broker_name",
            )?;
            patch_expect_error(
                &c,
                mastersystem,
                jvalue!({"profile": {"subsystem": {"broker_type": "http", "broker_name": "localhost"}}}),
                "has no port",
            )?;
            // UUID の形でない uuid
            patch_expect_error(
                &c,
                mastersystem,
                jvalue!({"profile": {"subsystem": {"broker_type": "http", "broker_name": own, "uuid": "not-a-uuid"}}}),
                "not-a-uuid",
            )?;
            patch_expect_error(
                &c,
                "/api/system/add_subsystem",
                jvalue!({"profile": {"mastersystem": {"type_name": "http", "name": own, "uuid": "not-a-uuid"}}}),
                "not-a-uuid",
            )?;
            patch_expect_error(
                &c,
                "/api/system/add_subsystem",
                jvalue!({"profile": {"mastersystem": {"type_name": "http", "name": own, "uuid": 1}}}),
                "not a string",
            )?;
            // profile が object でない
            patch_expect_error(&c, "/api/system/add_subsystem", jvalue!({"profile": 1}), "not object")?;
            assert_alive(&c)?;
            // つながっている System は増えていない
            let res: Value = c.client.get(c.url("/api/system/profile")).send()?.json()?;
            assert_eq!(res["mastersystem"], jvalue!([]), "{res}");
            assert_eq!(res["subsystems"], jvalue!([]), "{res}");
            Ok(())
        })
}
