//! 大きなデータを生バイトのまま送るフレーム形式 (方式 A、docs/spec/large-data.md §3)
//!
//! 実体は juiz_sdk::frame にある (Rust プラグインの C ABI のグルーと同じものを使うため、issue #329)。
//! ここにはホストだけが使うもの (トレースの文脈の読み書き、docs/spec/telemetry.md §7.3) を置く。

pub use juiz_sdk::frame::*;

use crate::telemetry::{BrokerSpan, TraceContext};

const TRACEPARENT: &str = "traceparent";
const TRACESTATE: &str = "tracestate";

/// W3C Trace Context の `tracestate` の長さの上限。超えたら送る側で落とす (docs/spec/telemetry.md §7.3)
pub const MAX_TRACESTATE_LEN: usize = 512;

/// 要求のヘッダに付ける `trace` (docs/spec/telemetry.md §7.3)。span の文脈を `traceparent`・`tracestate` にする。
/// span が無い (OTel を有効にしていない・feature が無い) ときは None
pub fn frame_trace(span: &BrokerSpan) -> Option<FrameTrace> {
    let mut traceparent = None;
    let mut tracestate = None;
    span.inject(|k, v| {
        if k == TRACEPARENT {
            traceparent = Some(v);
        } else if k == TRACESTATE {
            tracestate = Some(v);
        }
    });
    let tracestate = tracestate.filter(|s: &String| !s.is_empty() && s.len() <= MAX_TRACESTATE_LEN);
    traceparent.map(|traceparent| FrameTrace {
        traceparent,
        tracestate,
    })
}

/// 要求のフレームに `trace` を書く (docs/spec/telemetry.md §7.3)。要求でなければ何もしない
pub fn set_frame_trace(frame: &mut OutgoingFrame, span: &BrokerSpan) {
    if frame.header().kind == FrameKind::Request {
        frame.header_mut().trace = frame_trace(span);
    }
}

/// 届いたフレームのヘッダの `trace` を読む (docs/spec/telemetry.md §7.3)。
/// 要求でない・無い・壊れている・OTel を使っていないときは空 (受け手は新しい根にする)
pub fn remote_trace_context(header: &FrameHeader) -> TraceContext {
    match (&header.kind, &header.trace) {
        (FrameKind::Request, Some(t)) => TraceContext::extract(|k| match k {
            TRACEPARENT => Some(t.traceparent.as_str()),
            TRACESTATE => t.tracestate.as_deref(),
            _ => None,
        }),
        _ => TraceContext::default(),
    }
}
