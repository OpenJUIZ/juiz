//! ワイヤ形式のゴールデンテスト (C ABI)。HTTP と同じ golden と比べる (issue #743)
//!
//! 中身はブローカー共通のスイート (juiz_broker_suite::golden)。C ABI のブローカーはフレームの処理を
//! juiz_core の共通の処理 (juiz_core::cabi) に任せるので、tcptest で C ABI の経路の形を固定する。

use crate::common::*;
use juiz_broker_suite::golden;
use juiz_core::prelude::*;

#[test]
fn cabi_wire_format_matches_golden() -> JuizResult<()> {
    let _ = juiz_core::env_logger::try_init();
    let port = TCPTEST.port(5027);
    let manifest =
        TCPTEST.server_manifest("tcptest_wire_format_test", port, TCPTEST.port(8042), true);
    let broker_name = (TCPTEST.address)("localhost", port);
    golden::check_wire_format(
        "tcptest",
        manifest,
        TCPTEST.type_name,
        port,
        &broker_name,
        &|| (TCPTEST.new_crud_proxy)(&jvalue!({ "name": (TCPTEST.address)("localhost", port) })),
    )
}
