//! ワイヤ形式のゴールデンテスト (HTTP)。リファクタリングで形が変わらないことを確かめる (issue #743)
//!
//! 中身はブローカー共通のスイート (juiz_broker_suite::golden)。C ABI (tcptest) も同じ golden
//! (`brokers/broker_suite/golden/wire_format.json`) と比べる。形を変えたときは
//! `JUIZ_UPDATE_GOLDEN=1` を付けて走らせ、golden の差分を PR に載せる。

use juiz_broker_suite::fixture::rust_system_manifest;
use juiz_broker_suite::golden;
use juiz_core::prelude::*;
use juiz_core::HTTPBrokerProxy;

const PORT: i64 = 8023;

#[test]
fn http_wire_format_matches_golden() -> JuizResult<()> {
    crate::common::logger::init();
    let mut manifest =
        rust_system_manifest("http_wire_format_test", PORT, jvalue!([]), jvalue!({}));
    manifest["option"]["http_broker"]["start"] = jvalue!(true);
    let broker_name = format!("localhost:{PORT}");
    golden::check_wire_format("http", manifest, "http", PORT, &broker_name, &|| {
        Ok(Box::new(HTTPBrokerProxy::new(
            &jvalue!({ "name": format!("localhost:{PORT}") }),
        )?))
    })
}
