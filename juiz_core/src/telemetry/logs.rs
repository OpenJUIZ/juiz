//! feature `otel` のときのログ (docs/spec/telemetry.md §9)。
//!
//! `log` のログを OTel のログにも流す橋 (`opentelemetry-appender-log`) を、provider を置いたときだけ持つ。
//! 大域のロガーは [`super::JuizLogger`] で、env_logger に書いた後にここの [`forward`] を呼ぶ。
//! trace_id・span_id は SDK が流すときの `Context::current()` から付ける。

use crate::prelude::*;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

use opentelemetry_appender_log::OpenTelemetryLogBridge;
use opentelemetry_sdk::logs::{SdkLogger, SdkLoggerProvider};

type Bridge = OpenTelemetryLogBridge<SdkLoggerProvider, SdkLogger>;

/// OTel にログを流すか。ログ 1 件ごとにまずここだけを見る
static LOGGING: AtomicBool = AtomicBool::new(false);

/// 流す先の橋
static BRIDGE: RwLock<Option<Bridge>> = RwLock::new(None);

thread_local! {
    /// このスレッドのログを OTel に流さない (exporter の runtime のスレッド、流している最中)。
    /// OTel の SDK や exporter が出すログを OTel に流すと、送れないときに回り続けるため (§9)
    static SUPPRESSED: Cell<bool> = const { Cell::new(false) };
}

/// OTel に流さない target の頭。OTel の SDK・exporter とその下の通信、juiz の telemetry そのもの (§9)
const EXCLUDED_TARGETS: [&str; 7] = [
    "opentelemetry",
    "juiz_core::telemetry",
    "tonic",
    "h2",
    "hyper",
    "tower",
    "reqwest",
];

/// テストなどで、作った provider を直接使う。ログを OTel にも流し始める
pub fn install_logger_provider(provider: &SdkLoggerProvider) {
    let bridge = Bridge::new(provider);
    match BRIDGE.write() {
        Ok(mut g) => *g = Some(bridge),
        Err(p) => *p.into_inner() = Some(bridge),
    }
    LOGGING.store(true, Ordering::Release);
}

/// [`install_logger_provider`] で置いた橋を外す。provider の flush は呼んだ側で
pub fn uninstall_logger_provider() {
    LOGGING.store(false, Ordering::Release);
    match BRIDGE.write() {
        Ok(mut g) => *g = None,
        Err(p) => *p.into_inner() = None,
    }
}

/// 今 OTel にログを流しているか
pub fn logging_on() -> bool {
    LOGGING.load(Ordering::Acquire)
}

/// このスレッドのログを OTel に流さない印を付ける (exporter の runtime のスレッドの始めに呼ぶ)
pub(super) fn suppress_this_thread() {
    SUPPRESSED.with(|s| s.set(true));
}

fn excluded(target: &str) -> bool {
    EXCLUDED_TARGETS.iter().any(|t| {
        target
            .strip_prefix(t)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::") || rest.starts_with('_'))
    })
}

/// env_logger の段階 (`RUST_LOG`) を通ったログを OTel にも流す
#[inline]
pub(super) fn forward(record: &log::Record<'_>) {
    if !logging_on() {
        return;
    }
    forward_slow(record)
}

#[cold]
fn forward_slow(record: &log::Record) {
    if excluded(record.target()) || SUPPRESSED.with(|s| s.get()) {
        return;
    }
    let Ok(g) = BRIDGE.read() else {
        return;
    };
    let Some(bridge) = g.as_ref() else {
        return;
    };
    // 流している最中に SDK が出すログは流さない
    SUPPRESSED.with(|s| s.set(true));
    log::Log::log(bridge, record);
    SUPPRESSED.with(|s| s.set(false));
}

#[cfg(test)]
pub(super) fn is_excluded(target: &str) -> bool {
    excluded(target)
}
