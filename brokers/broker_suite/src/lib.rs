//! どのブローカーでも成り立つ確認をまとめたテスト用のクレート (issue #522)
//!
//! BrokerProxy を受け取って確かめる関数を集め、各ブローカーのテストから呼ぶ。
//!
//! - [`api`]: BrokerProxy の API を一通り呼ぶ確認。core・local・HTTP・IPC・qmp・Zenoh のすべてで走らせる。
//! - [`data`]: 画像・数の配列・Topic の push をフレームで送る確認。IPC・qmp・Zenoh で走らせる。
//! - [`remote`]: 別の System の qmp・Zenoh ブローカーに繋ぐテストの本体。qmp と Zenoh で同じものを走らせる。
//! - [`golden`]: ワイヤ形式のゴールデンテスト。CRUD の層を通る要求と応答を記録して golden と比べる。
//!   HTTP と C ABI (tcptest) で走らせる (リファクタリング Step 0、issue #743)。
//! - [`fixture`]: 確認の相手にする System の設定と、その中の Process・Container の名前。
//! - [`telemetry`] (feature `otel`): OpenTelemetry のトレースの文脈がブローカー越しに届くことの確認。
//!   IPC・qmp・Zenoh など JZF1 フレームを使うブローカーで走らせる (issue #714)。
//!
//! ブローカーに固有の確認 (HTTP の自分宛ての識別子、qmp の切断、Zenoh の共有メモリなど) は
//! 各ブローカーのテストに置く。置き場所の決まりは CONTRIBUTING.md の「テスト」節。

pub mod api;
pub mod data;
pub mod fixture;
pub mod golden;
pub mod remote;
pub mod support;
#[cfg(feature = "otel")]
pub mod telemetry;
