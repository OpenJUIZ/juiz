//! OpenTelemetry の薄い口 (docs/spec/telemetry.md §3.2)
//!
//! 差し込む側 (Process など) は `#[cfg(feature = "otel")]` を書かず、ここの関数と型だけを使う。
//! feature `otel` が無いビルドでは、関数は何もせず、型は大きさ 0 になる。
//! feature があっても conf で有効にしていなければ、span を作る関数は時刻も読まずに戻る。
//!
//! Step 1 (#711) は土台 (conf・初期化・終了) と Process の span (§6.2)。
//! Step 2 (#712) は System の中の伝播: Connection の span (§6.3)、Topic の publish・receive と
//! 受け手への link (§6.4)、スレッドをまたいで文脈を運ぶ口 (§7.6)。
//! Step 3 (#713) はブローカーの CLIENT・SERVER の span (§6.6) と、HTTP のヘッダでの文脈の読み書き (§7.2)。
//! Step 4 (#714) は JZF1 フレームの `trace` (§7.3、読み書きは brokers::frame) と、同じプロセスの中の
//! messenger ブローカーで文脈を運ぶこと (§7.6)。
//! Step 5 (#715) はメトリクス (§8、中身は metrics.rs) と EC の周期の span (§6.5、中身は ec.rs)。
//! Step 6 (#716) はログ (§9): 大域のロガー [`JuizLogger`] が env_logger と OTel の橋 (logs.rs) の両方へ配る。

#[cfg(not(feature = "otel"))]
mod noop;
mod options;
#[cfg(feature = "otel")]
mod otel;
#[cfg(feature = "otel")]
mod metrics;
#[cfg(feature = "otel")]
mod ec;
#[cfg(feature = "otel")]
mod logs;
#[cfg(test)]
mod tests;

pub use options::{
    check_endpoint, resolve, set_enable_option, set_endpoint_option, telemetry_conf, EcSpans,
    Protocol, TelemetryConf, TelemetrySettings,
};

#[cfg(not(feature = "otel"))]
use noop as imp;
#[cfg(feature = "otel")]
use otel as imp;

#[cfg(feature = "otel")]
pub use otel::{install_tracer_provider, uninstall_tracer_provider, SCHEMA_URL};
#[cfg(feature = "otel")]
pub use ec::{set_ec_spans, EcSpanProcessor, JuizSampler};
#[cfg(feature = "otel")]
pub use logs::{install_logger_provider, logging_on, uninstall_logger_provider};
#[cfg(feature = "otel")]
pub use metrics::{install_meter_provider, uninstall_meter_provider, DURATION_BOUNDARIES, SIZE_BOUNDARIES};
/// テストやベンチマークで provider を作るため、使っている版の API と SDK を出しておく
#[cfg(feature = "otel")]
pub use {opentelemetry, opentelemetry_sdk};

pub use imp::{
    BrokerSpan, ConnectionSpan, ConnectionSpanInfo, EcScope, ProcessSpan, ProcessSpanInfo,
    TopicReceive, TraceContext, TraceContextGuard,
};

use crate::prelude::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// このビルドに feature `otel` が入っているか
pub const BUILT_WITH_OTEL: bool = cfg!(feature = "otel");

/// Process の入口 (§6.2 の `juiz.process.operation`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessOperation {
    Call,
    CallPartial,
    Invoke,
    Execute,
    PushBy,
}

impl ProcessOperation {
    pub const ALL: [ProcessOperation; 5] = [
        ProcessOperation::Call,
        ProcessOperation::CallPartial,
        ProcessOperation::Invoke,
        ProcessOperation::Execute,
        ProcessOperation::PushBy,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            ProcessOperation::Call => "call",
            ProcessOperation::CallPartial => "call_partial",
            ProcessOperation::Invoke => "invoke",
            ProcessOperation::Execute => "execute",
            ProcessOperation::PushBy => "push_by",
        }
    }

    #[cfg_attr(not(feature = "otel"), allow(dead_code))] // otel の feature でだけ使う
    fn index(&self) -> usize {
        *self as usize
    }
}

/// Connection の操作 (§6.3)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionOperation {
    /// 上流の結果を下流へ送る (Push・Apply の接続)
    Push,
    /// 下流が上流の値を取りに行く (Pull の接続)
    Pull,
}

impl ConnectionOperation {
    pub fn as_str(&self) -> &'static str {
        match self {
            ConnectionOperation::Push => "push",
            ConnectionOperation::Pull => "pull",
        }
    }

    #[cfg_attr(not(feature = "otel"), allow(dead_code))] // otel の feature でだけ使う
    fn index(&self) -> usize {
        *self as usize
    }
}

/// ブローカー越しの要求の CRUD の別 (§6.6 の `juiz.broker.method`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrokerMethod {
    Create,
    Read,
    Update,
    Delete,
}

impl BrokerMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            BrokerMethod::Create => "create",
            BrokerMethod::Read => "read",
            BrokerMethod::Update => "update",
            BrokerMethod::Delete => "delete",
        }
    }

    /// `param` の `method_name` から (大文字・小文字は問わない)。知らない名前なら None
    pub fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("create") {
            Some(BrokerMethod::Create)
        } else if name.eq_ignore_ascii_case("read") {
            Some(BrokerMethod::Read)
        } else if name.eq_ignore_ascii_case("update") {
            Some(BrokerMethod::Update)
        } else if name.eq_ignore_ascii_case("delete") {
            Some(BrokerMethod::Delete)
        } else {
            None
        }
    }
}

/// ブローカー越しの要求 (§6.6)。span の名前と属性の元
#[derive(Debug, Clone, Copy)]
pub struct BrokerRequest<'a> {
    /// ブローカーの `type_name` (`http` など)
    pub broker_type: &'a str,
    pub method: BrokerMethod,
    pub class_name: &'a str,
    pub function_name: &'a str,
    /// `param` の `identifier`。無ければ None
    pub identifier: Option<&'a str>,
}

/// Topic の publish の span に足す event (§6.4)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicEvent {
    /// 転送先への push が失敗した (#301)
    PushFailed,
    /// 失敗が続いた転送先を外した (#301)
    SubscriberDropped,
}

impl TopicEvent {
    #[cfg_attr(not(feature = "otel"), allow(dead_code))] // otel の feature でだけ使う
    fn name(&self) -> &'static str {
        match self {
            TopicEvent::PushFailed => "juiz.topic.push_failed",
            TopicEvent::SubscriberDropped => "juiz.topic.subscriber_dropped",
        }
    }
}

/// Process の span に足す印 (§6.2 の `memo_hit` / `skipped` / `output_none`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessMark {
    MemoHit,
    Skipped,
    OutputNone,
}

impl ProcessMark {
    #[cfg_attr(not(feature = "otel"), allow(dead_code))] // otel の feature でだけ使う
    fn key(&self) -> &'static str {
        match self {
            ProcessMark::MemoHit => "juiz.process.memo_hit",
            ProcessMark::Skipped => "juiz.process.skipped",
            ProcessMark::OutputNone => "juiz.process.output_none",
        }
    }
}

/// System の起動の初めに呼ぶ (§4.6)。
///
/// conf の `option.telemetry` を読んで決め、有効なら provider を作って大域に置く。
/// 値の誤りはエラー (§4.5)。feature が無い・exporter が作れないときは警告を出して無効のまま続ける (§4.4・§10.3)。
/// 決めた値を返す (`option.telemetry` が無ければ None)。`system/profile` に載せるため
pub fn init(manifest: &Value, uuid: &str) -> JuizResult<Option<TelemetrySettings>> {
    let conf = telemetry_conf(manifest)?;
    let settings = resolve(&conf, |k| std::env::var(k).ok());
    if settings.enable {
        imp::start(&settings, &resource_info(manifest, uuid, &settings));
    }
    Ok(conf.present.then_some(settings))
}

/// System を止めるとき (ブローカーを止めた後) に呼ぶ。送り残しを flush して閉じる (合わせて 5 秒まで、§4.6)
pub fn shutdown() {
    imp::shutdown();
}

/// Process の span を始める (§6.2)。戻り値を落とすと span が閉じる。
///
/// 同じ Process の別の入口の中から呼ばれたときと、EC から動いているとき (Step 1〜4 は作らない、§13) は何もしない
#[inline]
pub fn process_span(info: &ProcessSpanInfo, op: ProcessOperation) -> ProcessSpan {
    imp::process_span(info, op)
}

/// EC が Process を動かす間、この値を持っておく。持っている間は、そのスレッドで Process の span を作らない。
/// ただし EC の周期の span (§6.5、`ec_spans` が `overrun`・`all`) の中では作る。
/// メトリクス (§8) はこの値によらず取る
#[inline]
pub fn ec_scope() -> EcScope {
    imp::ec_scope()
}

/// Connection の span を始める (§6.3)。戻り値を落とすと閉じる。
///
/// Topic へ送る接続は span を作らない (publish の span が publish した Process の子になる)。
/// Topic から受け手へ送る接続は span を作らず、受け手の Process の span を新しいトレースの根にして
/// Topic の span への link を付ける (§6.4)
#[inline]
pub fn connection_span(info: &ConnectionSpanInfo, op: ConnectionOperation) -> ConnectionSpan {
    imp::connection_span(info, op)
}

/// ほかの System から届いた値、juiz の外から取り込んだ値を Topic に配る間、この値を持っておく。
/// 持っている間に始まる Topic の span は `topic.receive` (CONSUMER) になる (§6.4)
#[inline]
pub fn topic_receive() -> TopicReceive {
    imp::topic_receive()
}

/// Topic の関数がほかの System・juiz の外へ値を送るたびに呼ぶ。
/// publish の span の `messaging.destination.subscription.count` に足す (§6.4)
#[inline]
pub fn topic_forwarded() {
    imp::topic_forwarded()
}

/// 今の Topic の span に event を足し、メトリクスの回数に足す (§6.4・§8.2)。
/// `topic_name` はネームスペースを含む Topic の名前、`subscriber` は転送先の System の UUID など
#[inline]
pub fn topic_event(event: TopicEvent, topic_name: &str, subscriber: &dyn std::fmt::Display) {
    imp::topic_event(event, topic_name, subscriber)
}

/// ブローカーの呼ぶ側 (BrokerProxy) の CLIENT span を始める (§6.6)。戻り値を落とすと閉じる。
///
/// `server` はつなぎ先 (`server.address`・`server.port`)。要求には [`BrokerSpan::inject`] で文脈を書く (§7)
#[inline]
pub fn broker_client_span(req: &BrokerRequest, server: Option<(&str, u16)>) -> BrokerSpan {
    imp::broker_client_span(req, server)
}

/// ブローカーが要求を受けたときの SERVER span を始める (§6.6)。戻り値を持っている間、そのスレッドの文脈になる。
///
/// `remote` は要求から読んだ文脈 ([`TraceContext::extract`])。空なら新しいトレースの根にする。
/// `known` は要求の class_name・function_name を振り分けの表が知っているか。
/// 知らなければ span の名前に要求の名前を使わない (数が限られないため。§6.6 の `_OTHER`)。
/// 有効にしていなければ `known` は呼ばない
#[inline]
pub fn broker_server_span(
    req: &BrokerRequest,
    known: impl FnOnce() -> bool,
    remote: TraceContext,
) -> BrokerSpan {
    imp::broker_server_span(req, known, remote)
}

/// ブローカーのどちらの側か (§8.2 の `juiz.broker.side`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrokerSide {
    /// 呼ぶ側 (BrokerProxy)
    Client,
    /// 受ける側 (ブローカーの受け口)
    Server,
}

impl BrokerSide {
    pub fn as_str(&self) -> &'static str {
        match self {
            BrokerSide::Client => "client",
            BrokerSide::Server => "server",
        }
    }
}

/// フレームの別 (§8.2 の `juiz.frame.kind`)。エラー応答は `response` に数える
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDirection {
    Request,
    Response,
}

impl FrameDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            FrameDirection::Request => "request",
            FrameDirection::Response => "response",
        }
    }
}

/// JZF1 フレームを 1 つ送った・受けたときに呼ぶ (§8.2 の `juiz.broker.frame.size`)。
/// `bytes` は先頭の 4 バイトから本体の終わりまで (共有メモリの本体は含めない)
#[inline]
pub fn frame_size(broker_type: &str, side: BrokerSide, direction: FrameDirection, bytes: u64) {
    imp::frame_size(broker_type, side, direction, bytes)
}

/// 共有メモリで本体を渡したときに呼ぶ (§8.2 の `juiz.broker.shm.bytes`)。送る側で数える
#[inline]
pub fn shm_bytes(broker_type: &str, bytes: u64) {
    imp::shm_bytes(broker_type, bytes)
}

/// EC の周期の予定 (§6.5・§8.2)。周期を持つ EC (timer_ec) が渡す
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EcSchedule {
    /// この回の予定の開始時刻
    pub scheduled: Instant,
    /// 設定した周期
    pub period: Duration,
}

/// EC の 1 周期を囲む口 (§6.5・§8.2)。ホストが `ExecutionContextCore` に置き、`svc` が周期ごとに呼ぶ。
///
/// EC のプラグインは自分の juiz_core を持つが、この trait は仮想関数で呼ぶので、プラグインの EC から呼ばれても
/// ホストのコード (ホストの provider) が動く。形は feature によらない (プラグインとホストで
/// `ExecutionContextCore` の形がそろうように、#322 のプラグインは feature otel を入れずにビルドする)
pub trait EcCycleObserver: Send + Sync {
    /// `body` (その周期の Process の実行) を 1 回呼ぶ。前後で時刻を測り、EC の span を作る
    fn cycle(&self, schedule: Option<EcSchedule>, body: &mut dyn FnMut());
}

/// EC ごとに 1 つ作る。feature `otel` が無ければ None (周期の処理に何も足さない)
pub fn ec_cycle_observer(
    ec_id: &str,
    type_name: &str,
    name: &str,
) -> Option<Arc<dyn EcCycleObserver>> {
    imp::ec_cycle_observer(ec_id, type_name, name)
}

/// juiz の大域のロガー (§9)。env_logger (標準エラー) に書き、OTel のログを流しているときは OTel にも流す。
///
/// `log` の大域のロガーは 1 つなので、両方へ配るこのロガーを置く。OTel に流す段階は env_logger と同じ (`RUST_LOG`)。
/// OTel に流すのは `option.telemetry.logs: true` で [`init`] したときだけ (feature `otel` が無ければ流さない)
pub struct JuizLogger {
    inner: env_logger::Logger,
}

impl JuizLogger {
    /// env_logger の既定 (`RUST_LOG`・`RUST_LOG_STYLE`) で作る
    pub fn from_env() -> Self {
        Self::new(env_logger::Builder::from_default_env().build())
    }

    pub fn new(inner: env_logger::Logger) -> Self {
        JuizLogger { inner }
    }

    /// このロガーの最大の段階 (`log::set_max_level` に渡す)
    pub fn filter(&self) -> log::LevelFilter {
        self.inner.filter()
    }
}

impl log::Log for JuizLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &log::Record) {
        if !self.inner.matches(record) {
            return;
        }
        self.inner.log(record);
        imp::forward_log(record);
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

/// [`JuizLogger`] を大域のロガーに置く (`env_logger::try_init` の代わり)。すでに置かれていればエラー
pub fn init_logger() -> Result<(), log::SetLoggerError> {
    let logger = JuizLogger::from_env();
    let max = logger.filter();
    log::set_boxed_logger(Box::new(logger))?;
    log::set_max_level(max);
    Ok(())
}

/// Resource の属性 (§5) の元
#[derive(Debug, Clone, Default)]
pub struct ResourceInfo {
    pub service_name: String,
    pub namespace: Option<String>,
    pub instance_id: String,
    pub system_name: Option<String>,
    pub package_name: Option<String>,
    pub package_version: Option<String>,
}

fn resource_info(manifest: &Value, uuid: &str, s: &TelemetrySettings) -> ResourceInfo {
    let system_name = crate::naming::name_of_manifest(manifest);
    let namespace = crate::naming::namespace_of_manifest(manifest);
    let namespace = (!namespace.is_empty()).then_some(namespace);
    // 既定は「ネームスペース付きの登録名」(§5)
    let registered = system_name
        .as_ref()
        .map(|n| crate::naming::registered_name(namespace.as_deref().unwrap_or(""), n));
    let package = manifest.get("package");
    let pkg = |k: &str| {
        package
            .and_then(|p| p.get(k))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    ResourceInfo {
        service_name: s
            .service_name
            .clone()
            .or(registered)
            .unwrap_or_else(|| "juiz".to_owned()),
        namespace,
        instance_id: uuid.to_owned(),
        system_name,
        package_name: pkg("name"),
        package_version: pkg("version"),
    }
}
