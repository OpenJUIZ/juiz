//! feature `otel` が無いときの中身。どれも何もせず、型は大きさ 0 (docs/spec/telemetry.md §3.2)

use super::{ProcessMark, ProcessOperation, ResourceInfo, TelemetrySettings};
use crate::prelude::*;
use juiz_sdk::process_identifier::ProcessIdentifier;

pub(super) fn start(_s: &TelemetrySettings, _info: &ResourceInfo) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WARNED: AtomicBool = AtomicBool::new(false);
    if WARNED.swap(true, Ordering::Relaxed) {
        return;
    }
    log::warn!("option.telemetry.enable is set but this juiz was built without the feature otel");
}

#[inline(always)]
pub(super) fn shutdown() {}

/// Process ごとの span の名前と属性 (feature が無いので空)
#[derive(Debug)]
pub struct ProcessSpanInfo;

impl ProcessSpanInfo {
    #[inline(always)]
    pub fn new(_manifest: &ProcessManifest, _id: &ProcessIdentifier) -> Self {
        ProcessSpanInfo
    }

    #[inline(always)]
    pub fn mark(&self, _mark: ProcessMark) {}
}

/// Process の span (feature が無いので空)
pub struct ProcessSpan;

impl ProcessSpan {
    #[inline(always)]
    pub fn record<T>(&self, _result: &JuizResult<T>) {}
}

#[inline(always)]
pub(super) fn process_span(_info: &ProcessSpanInfo, _op: ProcessOperation) -> ProcessSpan {
    ProcessSpan
}

/// EC の中の印 (feature が無いので空)
pub struct EcScope;

#[inline(always)]
pub(super) fn ec_scope() -> EcScope {
    EcScope
}
