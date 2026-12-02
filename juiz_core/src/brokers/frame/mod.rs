//! 大きなデータを生バイトのまま送るフレーム形式 (方式 A、docs/spec/large-data.md §3)
//!
//! 実体は juiz_sdk::frame にある (Rust プラグインの C ABI のグルーと同じものを使うため、issue #329)。
//! ここにはホストだけが使うもの (トレースの文脈の読み書き、docs/spec/telemetry.md §7.3、
//! フレームの大きさのメトリクス、§8.2) を置く。

pub use juiz_sdk::frame::*;

use std::io::{Read, Write};

use crate::prelude::*;
use crate::telemetry::{self, BrokerSide, BrokerSpan, FrameDirection, TraceContext};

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

/// 読み書きしたバイト数を数える
struct Counting<T> {
    inner: T,
    bytes: u64,
}

impl<T: Read> Read for Counting<T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }
}

impl<T: Write> Write for Counting<T> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn direction_of(kind: FrameKind) -> FrameDirection {
    match kind {
        FrameKind::Request => FrameDirection::Request,
        _ => FrameDirection::Response,
    }
}

/// フレームを 1 つ読み、大きさをメトリクスに足す (docs/spec/telemetry.md §8.2 の `juiz.broker.frame.size`)
pub fn read_frame_measured<R: Read>(
    r: &mut R,
    limits: &FrameLimits,
    broker_type: &str,
    side: BrokerSide,
) -> Result<IncomingFrame, FrameReadError> {
    let mut c = Counting { inner: r, bytes: 0 };
    let f = read_frame(&mut c, limits);
    if let Ok(f) = &f {
        telemetry::frame_size(broker_type, side, direction_of(f.kind()), c.bytes);
    }
    f
}

/// フレームを 1 つ書き、大きさをメトリクスに足す (docs/spec/telemetry.md §8.2 の `juiz.broker.frame.size`)
pub fn write_frame_measured<W: Write>(
    frame: &OutgoingFrame,
    w: &mut W,
    broker_type: &str,
    side: BrokerSide,
) -> JuizResult<()> {
    let mut c = Counting { inner: w, bytes: 0 };
    frame.write_to(&mut c)?;
    telemetry::frame_size(broker_type, side, direction_of(frame.header().kind), c.bytes);
    Ok(())
}
