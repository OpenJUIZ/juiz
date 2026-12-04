//! feature `otel` が無いときの中身。どれも何もせず、型は大きさ 0 (docs/spec/telemetry.md §3.2)

use super::{
    BrokerRequest, BrokerSide, ConnectionOperation, EcCycleObserver, FrameDirection, ProcessMark,
    ProcessOperation, ResourceInfo, TelemetrySettings, TopicEvent,
};
use std::sync::Arc;
use crate::prelude::*;
use juiz_sdk::connections::ConnectionProfile;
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

/// ログを OTel に流す (feature が無いので何もしない、§9)
#[inline(always)]
pub(super) fn forward_log(_record: &log::Record) {}

/// Process ごとの span の名前と属性 (feature が無いので空)
#[derive(Debug)]
pub struct ProcessSpanInfo;

impl ProcessSpanInfo {
    #[inline(always)]
    pub fn new(_manifest: &ProcessManifest, _id: &ProcessIdentifier) -> Self {
        ProcessSpanInfo
    }

    /// Topic の Process の span の名前と属性 (§6.4)
    #[inline(always)]
    pub fn new_topic(_topic_name: &str) -> Self {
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

/// Connection ごとの span の名前と属性 (feature が無いので空)
#[derive(Debug, Clone)]
pub struct ConnectionSpanInfo;

impl ConnectionSpanInfo {
    #[inline(always)]
    pub fn new(_profile: &ConnectionProfile) -> Self {
        ConnectionSpanInfo
    }
}

/// Connection の span (feature が無いので空)
pub struct ConnectionSpan;

impl ConnectionSpan {
    #[inline(always)]
    pub fn record<T>(&self, _result: &JuizResult<T>) {}

    #[inline(always)]
    pub fn case_unmatched(&self) {}
}

#[inline(always)]
pub(super) fn connection_span(
    _info: &ConnectionSpanInfo,
    _op: ConnectionOperation,
) -> ConnectionSpan {
    ConnectionSpan
}

/// Topic の受け取りの印 (feature が無いので空)
pub struct TopicReceive;

#[inline(always)]
pub(super) fn topic_receive() -> TopicReceive {
    TopicReceive
}

#[inline(always)]
pub(super) fn topic_forwarded() {}

#[inline(always)]
pub(super) fn topic_event(
    _event: TopicEvent,
    _topic_name: &str,
    _subscriber: &dyn std::fmt::Display,
) {
}

#[inline(always)]
pub(super) fn frame_size(
    _broker_type: &str,
    _side: BrokerSide,
    _direction: FrameDirection,
    _bytes: u64,
) {
}

#[inline(always)]
pub(super) fn shm_bytes(_broker_type: &str, _bytes: u64) {}

#[inline(always)]
pub(super) fn ec_cycle_observer(
    _ec_id: &str,
    _type_name: &str,
    _name: &str,
) -> Option<Arc<dyn EcCycleObserver>> {
    None
}

/// スレッドをまたいで運ぶ文脈 (feature が無いので空)
#[derive(Debug, Clone, Default)]
pub struct TraceContext;

impl TraceContext {
    #[inline(always)]
    pub fn current() -> Self {
        TraceContext
    }

    #[inline(always)]
    pub fn extract<'a>(_get: impl Fn(&str) -> Option<&'a str>) -> Self {
        TraceContext
    }

    #[inline(always)]
    pub fn attach(self) -> TraceContextGuard {
        TraceContextGuard
    }

    #[inline(always)]
    pub fn inject(&self, _set: impl FnMut(&str, String)) {}
}

/// [`TraceContext::attach`] の戻り値 (feature が無いので空)
pub struct TraceContextGuard;

/// ブローカーの CLIENT・SERVER の span (feature が無いので空)
pub struct BrokerSpan;

impl BrokerSpan {
    #[inline(always)]
    pub fn record<T>(&self, _result: &JuizResult<T>) {}

    #[inline(always)]
    pub fn inject(&self, _set: impl FnMut(&str, String)) {}
}

#[inline(always)]
pub(super) fn broker_client_span(_req: &BrokerRequest, _server: Option<(&str, u16)>) -> BrokerSpan {
    BrokerSpan
}

#[inline(always)]
pub(super) fn broker_server_span(
    _req: &BrokerRequest,
    _known: impl FnOnce() -> bool,
    _remote: TraceContext,
) -> BrokerSpan {
    BrokerSpan
}
