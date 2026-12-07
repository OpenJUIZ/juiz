//! local ブローカー: 同じプロセスの中で、呼ぶ側のスレッドからブローカーのスレッドへ要求を渡すブローカー。
//!
//! 他の CRUD 系のブローカー (HTTP・IPC・C ABI) と同じく、クライアント側は [`CRUDBrokerProxyAdapter`] に
//! [`LocalBrokerProxy`] を載せ、サーバー側は [`CRUDBroker`] の振り分けを使う (issue #748)。
//! 要求 ([`LocalRequest`]) は method_name・class_name・function_name を param に持つ CapsuleMap で、
//! 応答は要求ごとのチャンネルで返す。
//!
//! [`CRUDBrokerProxyAdapter`]: crate::brokers::CRUDBrokerProxyAdapter
//! [`CRUDBroker`]: crate::brokers::CRUDBroker

mod local_broker;
mod local_broker_proxy;

use std::sync::mpsc;

use crate::prelude::*;
use crate::telemetry::TraceContext;

pub(crate) use local_broker::create_local_broker_factory;
pub(crate) use local_broker_proxy::create_local_broker_proxy_factory;

/// local ブローカーの種類の名前 (`local://local/...`)
pub(crate) const LOCAL_TYPE_NAME: &str = "local";

/// local ブローカーへの要求。
///
/// 呼ぶ側のスレッドの文脈 ([`TraceContext`]) も一緒に渡し、ブローカーのスレッドで attach して、
/// そこで動く Process の span を呼ぶ側の span の子にする (docs/spec/telemetry.md §7.6)。
/// 同じプロセスの中なので、CLIENT・SERVER の span は作らない (§6.6)
pub(crate) struct LocalRequest {
    pub map: CapsuleMap,
    pub context: TraceContext,
    /// 応答を返す先。要求ごとに作るので、待ちきれずに諦めた要求の応答が次の要求に混ざらない
    pub reply: mpsc::Sender<JuizResult<CapsulePtr>>,
}

/// クライアント側 (要求を送る) とブローカー側 (要求を受ける) のチャンネルを作る
pub(crate) fn local_channel() -> (mpsc::Sender<LocalRequest>, mpsc::Receiver<LocalRequest>) {
    mpsc::channel()
}
