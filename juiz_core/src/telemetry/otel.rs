//! feature `otel` のときの中身 (docs/spec/telemetry.md §3〜§6、§10)。
//! メトリクス (§8) は metrics.rs、EC の周期の span (§6.5) は ec.rs、ログ (§9) は logs.rs

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use opentelemetry::propagation::{Extractor, Injector, TextMapPropagator};
use opentelemetry::trace::{
    Link, Span as _, SpanContext, SpanKind, Status, TraceContextExt, Tracer as _,
    TracerProvider as _,
};
use opentelemetry::{Context, ContextGuard, InstrumentationScope, KeyValue};
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::logs::{BatchLogProcessor, LogBatch, LogExporter, SdkLoggerProvider};
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::{
    BatchSpanProcessor, Sampler, SdkTracer, SdkTracerProvider, SpanData, SpanExporter,
};
use opentelemetry_sdk::Resource;

pub(super) use super::ec::ec_cycle_observer;
use super::ec::{self, CycleMode, EcSpanProcessor, JuizSampler};
use super::metrics::{self, metering, with_instruments};
pub(super) use super::logs::forward as forward_log;
use super::logs;
pub(super) use super::metrics::{frame_size, shm_bytes};
use super::{
    BrokerRequest, BrokerSide, ConnectionOperation, ProcessMark, ProcessOperation, Protocol,
    ResourceInfo, TelemetrySettings, TopicEvent,
};
use crate::prelude::*;
use juiz_sdk::anyhow;
use juiz_sdk::connection_identifier::ConnectionIdentifier;
use juiz_sdk::connections::{ConnectionProfile, ConnectionType};
use juiz_sdk::process_identifier::ProcessIdentifier;

/// 属性の名前の基にする semantic conventions の版 (§6.1)。opentelemetry-semantic-conventions 0.33.1 の SCHEMA_URL
pub const SCHEMA_URL: &str = "https://opentelemetry.io/schemas/1.42.0";

/// 終了時の flush の上限 (§4.6)
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// 送れなかったときの警告の間隔 (§10.3)
const WARN_INTERVAL: Duration = Duration::from_secs(60);

/// Process の span を作るか。呼び出しの道筋はまずここだけを見る (§10.1)
static TRACING: AtomicBool = AtomicBool::new(false);

/// span を作る tracer
static TRACER: RwLock<Option<SdkTracer>> = RwLock::new(None);

/// 動いている provider と、exporter を動かす tokio の runtime
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

struct Active {
    provider: Option<SdkTracerProvider>,
    meter_provider: Option<SdkMeterProvider>,
    logger_provider: Option<SdkLoggerProvider>,
    /// gRPC (tonic)・HTTP (hyper) の exporter は tokio の上で動く。System の runtime とは分けて持つ
    runtime: Option<tokio::runtime::Runtime>,
}

thread_local! {
    /// このスレッドで今 span を持っている Process (ProcessSpanInfo の番地)。0 なら無い
    static CURRENT_PROCESS: Cell<usize> = const { Cell::new(0) };
    /// EC の中か (入れ子の数)
    static EC_DEPTH: Cell<u32> = const { Cell::new(0) };
    /// Topic から受け手へ配る間、受け手の Process の span に付ける link と属性 (§6.4)。
    /// 次に始まる Process の span が 1 度だけ使う
    static PENDING_LINK: RefCell<Option<(SpanContext, Vec<KeyValue>)>> = const { RefCell::new(None) };
    /// 次に始まる Topic の span を `topic.receive` にする (§6.4)
    static TOPIC_RECEIVING: Cell<bool> = const { Cell::new(false) };
    /// 今の Topic の publish の span で、値を渡した受け手の数 (§6.4 の subscription.count)
    static TOPIC_DELIVERIES: Cell<i64> = const { Cell::new(0) };
    /// EC の周期の span の中か (§6.5)。中なら EC の下でも span を作る
    pub(super) static EC_CYCLE: Cell<CycleMode> = const { Cell::new(CycleMode::None) };
}

#[inline]
pub(super) fn tracing_on() -> bool {
    TRACING.load(Ordering::Acquire)
}

/// このスレッドで今 span を作るか。EC の下では、周期の span の中だけ作る (§6.5)
#[inline]
pub(super) fn tracing_here() -> bool {
    tracing_on()
        && (EC_DEPTH.with(|d| d.get()) == 0 || EC_CYCLE.with(|c| c.get()) != CycleMode::None)
}

pub(super) fn current_tracer_for_ec() -> Option<SdkTracer> {
    current_tracer()
}

fn current_tracer() -> Option<SdkTracer> {
    match TRACER.read() {
        Ok(g) => g.clone(),
        Err(_) => None,
    }
}

fn tracer_from(provider: &SdkTracerProvider) -> SdkTracer {
    let scope = InstrumentationScope::builder("juiz")
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_schema_url(SCHEMA_URL)
        .build();
    provider.tracer_with_scope(scope)
}

fn set_tracer(t: Option<SdkTracer>) {
    let on = t.is_some();
    match TRACER.write() {
        Ok(mut g) => *g = t,
        Err(p) => *p.into_inner() = t,
    }
    TRACING.store(on, Ordering::Release);
}

/// テストなどで、作った provider を直接使う (§4.6)。大域の provider にも置く
pub fn install_tracer_provider(provider: SdkTracerProvider) {
    set_tracer(Some(tracer_from(&provider)));
    opentelemetry::global::set_tracer_provider(provider);
}

/// [`install_tracer_provider`] で置いた provider を外す (span を作らなくなる)。provider の flush は呼んだ側で
pub fn uninstall_tracer_provider() {
    set_tracer(None);
    opentelemetry::global::set_tracer_provider(
        opentelemetry::trace::noop::NoopTracerProvider::new(),
    );
}

fn resource(info: &ResourceInfo) -> Resource {
    let mut attrs = vec![
        KeyValue::new("service.instance.id", info.instance_id.clone()),
        KeyValue::new("service.version", env!("CARGO_PKG_VERSION")),
        KeyValue::new("process.pid", std::process::id() as i64),
    ];
    if let Some(ns) = &info.namespace {
        attrs.push(KeyValue::new("service.namespace", ns.clone()));
    }
    if let Some(n) = &info.system_name {
        attrs.push(KeyValue::new("juiz.system.name", n.clone()));
    }
    if let Some(n) = &info.package_name {
        attrs.push(KeyValue::new("juiz.package.name", n.clone()));
    }
    if let Some(v) = &info.package_version {
        attrs.push(KeyValue::new("juiz.package.version", v.clone()));
    }
    let h = crate::naming::host_name();
    if !h.is_empty() {
        attrs.push(KeyValue::new("host.name", h));
    }
    // Resource::builder() は OTEL_RESOURCE_ATTRIBUTES・OTEL_SERVICE_NAME を読む。juiz の値を後から書いて勝たせる (§5)
    Resource::builder()
        .with_attributes(attrs)
        .with_service_name(info.service_name.clone())
        .build()
}

fn build_exporter(s: &TelemetrySettings) -> Result<opentelemetry_otlp::SpanExporter, String> {
    use opentelemetry_otlp::WithExportConfig;
    match effective_protocol(s.protocol) {
        Protocol::Grpc => {
            let mut b = opentelemetry_otlp::SpanExporter::builder().with_tonic();
            if let Some(e) = &s.endpoint {
                b = b.with_endpoint(e.clone());
            }
            b.build().map_err(|e| e.to_string())
        }
        #[cfg(feature = "otel-http")]
        Protocol::HttpProtobuf => {
            let mut b = opentelemetry_otlp::SpanExporter::builder()
                .with_http()
                .with_protocol(opentelemetry_otlp::Protocol::HttpBinary);
            if let Some(e) = &s.endpoint {
                // conf の endpoint は基の URL。信号ごとの道は juiz が足す (§4.1)
                b = b.with_endpoint(format!("{}/v1/traces", e.trim_end_matches('/')));
            }
            b.build().map_err(|e| e.to_string())
        }
        #[cfg(not(feature = "otel-http"))]
        Protocol::HttpProtobuf => unreachable!(),
    }
}

fn build_metric_exporter(
    s: &TelemetrySettings,
) -> Result<opentelemetry_otlp::MetricExporter, String> {
    use opentelemetry_otlp::WithExportConfig;
    match effective_protocol(s.protocol) {
        Protocol::Grpc => {
            let mut b = opentelemetry_otlp::MetricExporter::builder().with_tonic();
            if let Some(e) = &s.endpoint {
                b = b.with_endpoint(e.clone());
            }
            b.build().map_err(|e| e.to_string())
        }
        #[cfg(feature = "otel-http")]
        Protocol::HttpProtobuf => {
            let mut b = opentelemetry_otlp::MetricExporter::builder()
                .with_http()
                .with_protocol(opentelemetry_otlp::Protocol::HttpBinary);
            if let Some(e) = &s.endpoint {
                b = b.with_endpoint(format!("{}/v1/metrics", e.trim_end_matches('/')));
            }
            b.build().map_err(|e| e.to_string())
        }
        #[cfg(not(feature = "otel-http"))]
        Protocol::HttpProtobuf => unreachable!(),
    }
}

fn build_log_exporter(s: &TelemetrySettings) -> Result<opentelemetry_otlp::LogExporter, String> {
    use opentelemetry_otlp::WithExportConfig;
    match effective_protocol(s.protocol) {
        Protocol::Grpc => {
            let mut b = opentelemetry_otlp::LogExporter::builder().with_tonic();
            if let Some(e) = &s.endpoint {
                b = b.with_endpoint(e.clone());
            }
            b.build().map_err(|e| e.to_string())
        }
        #[cfg(feature = "otel-http")]
        Protocol::HttpProtobuf => {
            let mut b = opentelemetry_otlp::LogExporter::builder()
                .with_http()
                .with_protocol(opentelemetry_otlp::Protocol::HttpBinary);
            if let Some(e) = &s.endpoint {
                b = b.with_endpoint(format!("{}/v1/logs", e.trim_end_matches('/')));
            }
            b.build().map_err(|e| e.to_string())
        }
        #[cfg(not(feature = "otel-http"))]
        Protocol::HttpProtobuf => unreachable!(),
    }
}

/// feature `otel-http` が無いときの http/protobuf は gRPC にする (§4.4)
fn effective_protocol(p: Protocol) -> Protocol {
    if p == Protocol::HttpProtobuf && !cfg!(feature = "otel-http") {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Ordering::Relaxed) {
            log::warn!("option.telemetry.protocol is http/protobuf but this juiz was built without the feature otel-http. grpc is used.");
        }
        return Protocol::Grpc;
    }
    p
}

pub(super) fn start(s: &TelemetrySettings, info: &ResourceInfo) {
    let mut active = match ACTIVE.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if active.is_some() {
        log::warn!("OpenTelemetry is already started in this process. The second System uses the first one.");
        return;
    }
    if !s.traces && !s.metrics && !s.logs {
        log::info!("option.telemetry.traces, metrics and logs are false. Nothing is sent.");
        return;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("juiz_otel")
        // exporter (tonic・hyper) が出すログを OTel に流さない (§9)
        .on_thread_start(logs::suppress_this_thread)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            log::warn!(
                "OpenTelemetry is disabled: failed to start the runtime for the exporter ({e})."
            );
            return;
        }
    };
    // tonic の channel は作るときに今の runtime に仕事を置くので、runtime の中で作る
    let (exporter, metric_exporter, log_exporter) = {
        let _g = runtime.enter();
        (
            s.traces.then(|| build_exporter(s)),
            s.metrics.then(|| build_metric_exporter(s)),
            s.logs.then(|| build_log_exporter(s)),
        )
    };
    let (exporter, metric_exporter, log_exporter) = match (
        exporter.transpose(),
        metric_exporter.transpose(),
        log_exporter.transpose(),
    ) {
        (Ok(e), Ok(m), Ok(l)) => (e, m, l),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            log::warn!("OpenTelemetry is disabled: failed to create the OTLP exporter ({e}).");
            return;
        }
    };
    let resource = resource(info);
    let provider = exporter.map(|exporter| {
        let exporter = JuizExporter {
            inner: exporter,
            handle: runtime.handle().clone(),
            last_warned: Mutex::new(None),
        };
        let sampler = JuizSampler::new(Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(
            s.sample_ratio,
        ))));
        // EC の周期の span を、周期を超えた回だけ流す箱を Batch の手前に挟む (§6.5)
        let processor = EcSpanProcessor::new(BatchSpanProcessor::builder(exporter).build());
        let provider = SdkTracerProvider::builder()
            .with_sampler(sampler)
            .with_resource(resource.clone())
            .with_span_processor(processor)
            .build();
        ec::set_ec_spans(s.ec_spans);
        install_tracer_provider(provider.clone());
        provider
    });
    let meter_provider = metric_exporter.map(|exporter| {
        let exporter = JuizMetricExporter {
            inner: exporter,
            handle: runtime.handle().clone(),
            last_warned: Mutex::new(None),
        };
        // 送る間隔は OTEL_METRIC_EXPORT_INTERVAL (既定 60 秒、§4.3)。PeriodicReader が読む
        let provider = SdkMeterProvider::builder()
            .with_resource(resource.clone())
            .with_reader(PeriodicReader::builder(exporter).build())
            .build();
        metrics::install_meter_provider(provider.clone());
        provider
    });
    let logger_provider = log_exporter.map(|exporter| {
        let exporter = JuizLogExporter {
            inner: exporter,
            handle: runtime.handle().clone(),
            last_warned: Mutex::new(None),
        };
        let provider = SdkLoggerProvider::builder()
            .with_resource(resource.clone())
            .with_log_processor(BatchLogProcessor::builder(exporter).build())
            .build();
        logs::install_logger_provider(&provider);
        provider
    });
    let signals: Vec<&str> = [
        (provider.is_some(), "traces"),
        (meter_provider.is_some(), "metrics"),
        (logger_provider.is_some(), "logs"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    log::info!(
        "OpenTelemetry {} sent to {} by {} as service.name={}.",
        signals.join(", "),
        s.endpoint
            .as_deref()
            .unwrap_or("the endpoint of OTEL_EXPORTER_OTLP_* or the default"),
        effective_protocol(s.protocol).as_str(),
        info.service_name
    );
    *active = Some(Active {
        provider,
        meter_provider,
        logger_provider,
        runtime: Some(runtime),
    });
}

pub(super) fn shutdown() {
    let taken = match ACTIVE.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    let Some(mut a) = taken else {
        return;
    };
    set_tracer(None);
    metrics::uninstall_meter_provider();
    logs::uninstall_logger_provider();
    let started = Instant::now();
    if let Some(p) = a.provider.take() {
        if let Err(e) = p.shutdown_with_timeout(SHUTDOWN_TIMEOUT) {
            log::warn!("OpenTelemetry: some spans may not be sent ({e}).");
        }
    }
    if let Some(p) = a.meter_provider.take() {
        // flush は合わせて 5 秒まで (§4.6)
        if let Err(e) = p.shutdown_with_timeout(SHUTDOWN_TIMEOUT.saturating_sub(started.elapsed()))
        {
            log::warn!("OpenTelemetry: some metrics may not be sent ({e}).");
        }
    }
    if let Some(p) = a.logger_provider.take() {
        if let Err(e) = p.shutdown_with_timeout(SHUTDOWN_TIMEOUT.saturating_sub(started.elapsed()))
        {
            log::warn!("OpenTelemetry: some logs may not be sent ({e}).");
        }
    }
    if let Some(rt) = a.runtime.take() {
        rt.shutdown_timeout(SHUTDOWN_TIMEOUT.saturating_sub(started.elapsed()));
    }
}

/// OTLP の exporter を包む。
/// - 送る仕事を exporter 用の runtime の上で動かす (BatchSpanProcessor のスレッドは tokio の外なので)
/// - 送れなかったら警告を出す。同じ警告は 1 分に 1 回まで (§10.3)
#[derive(Debug)]
struct JuizExporter<E: SpanExporter> {
    inner: E,
    handle: tokio::runtime::Handle,
    last_warned: Mutex<Option<Instant>>,
}

impl<E: SpanExporter> JuizExporter<E> {
    fn warn(&self, e: &dyn std::fmt::Display) {
        let mut last = match self.last_warned.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if last.is_some_and(|t| t.elapsed() < WARN_INTERVAL) {
            return;
        }
        *last = Some(Instant::now());
        log::warn!("OpenTelemetry: failed to send spans ({e}). The same warning is shown at most once a minute.");
    }
}

impl<E: SpanExporter> SpanExporter for JuizExporter<E> {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        let r = self.handle.block_on(self.inner.export(batch));
        if let Err(e) = &r {
            self.warn(e);
        }
        r
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource)
    }
}

/// メトリクスの OTLP の exporter を包む ([`JuizExporter`] と同じ。PeriodicReader のスレッドも tokio の外)
#[derive(Debug)]
struct JuizMetricExporter<E: opentelemetry_sdk::metrics::exporter::PushMetricExporter> {
    inner: E,
    handle: tokio::runtime::Handle,
    last_warned: Mutex<Option<Instant>>,
}

impl<E: opentelemetry_sdk::metrics::exporter::PushMetricExporter>
    opentelemetry_sdk::metrics::exporter::PushMetricExporter for JuizMetricExporter<E>
{
    async fn export(
        &self,
        metrics: &opentelemetry_sdk::metrics::data::ResourceMetrics,
    ) -> OTelSdkResult {
        let r = self.handle.block_on(self.inner.export(metrics));
        if let Err(e) = &r {
            let mut last = match self.last_warned.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if !last.is_some_and(|t| t.elapsed() < WARN_INTERVAL) {
                *last = Some(Instant::now());
                log::warn!("OpenTelemetry: failed to send metrics ({e}). The same warning is shown at most once a minute.");
            }
        }
        r
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn temporality(&self) -> opentelemetry_sdk::metrics::Temporality {
        self.inner.temporality()
    }
}

/// ログの OTLP の exporter を包む ([`JuizExporter`] と同じ。BatchLogProcessor のスレッドも tokio の外)。
/// 送れなかった警告は target が juiz_core::telemetry なので OTel には流さない (§9)
#[derive(Debug)]
struct JuizLogExporter<E: LogExporter> {
    inner: E,
    handle: tokio::runtime::Handle,
    last_warned: Mutex<Option<Instant>>,
}

impl<E: LogExporter> LogExporter for JuizLogExporter<E> {
    async fn export(&self, batch: LogBatch<'_>) -> OTelSdkResult {
        let r = self.handle.block_on(self.inner.export(batch));
        if let Err(e) = &r {
            let mut last = match self.last_warned.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if !last.is_some_and(|t| t.elapsed() < WARN_INTERVAL) {
                *last = Some(Instant::now());
                log::warn!("OpenTelemetry: failed to send logs ({e}). The same warning is shown at most once a minute.");
            }
        }
        r
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource)
    }
}

/// Process ごとに 1 度だけ作る span の名前と属性 (§6.2)。呼び出しのたびに文字列を組み立てない
#[derive(Debug)]
pub struct ProcessSpanInfo {
    names: [Cow<'static, str>; 5],
    attributes: Vec<KeyValue>,
    /// `juiz.process.duration` の属性 (§8.2)。入口ごと
    metric_attributes: [Arc<[KeyValue]>; 5],
    /// Topic の Process のとき (§6.4)
    topic: Option<TopicSpanInfo>,
}

/// Topic の span の名前と属性 (§6.4)
#[derive(Debug)]
struct TopicSpanInfo {
    publish: Cow<'static, str>,
    receive: Cow<'static, str>,
    attributes: Vec<KeyValue>,
    /// `juiz.topic.publish` の属性 (§8.2)
    metric_attributes: [KeyValue; 1],
}

/// messaging の属性 (§6.4)。`messaging.system`・`messaging.destination.name`
fn messaging_attributes(topic_name: &str) -> Vec<KeyValue> {
    vec![
        KeyValue::new("messaging.system", "juiz"),
        KeyValue::new("messaging.destination.name", topic_name.to_owned()),
    ]
}

impl ProcessSpanInfo {
    pub fn new(manifest: &ProcessManifest, id: &ProcessIdentifier) -> Self {
        let name = manifest.name.clone().unwrap_or_default();
        let display = match &manifest.container_name {
            Some(c) => format!("{c}.{name}"),
            None => name,
        };
        let names = ProcessOperation::ALL
            .map(|op| Cow::Owned(format!("process.{} {display}", op.as_str())));
        let id_str: String = id.clone().into();
        let metric_attributes = ProcessOperation::ALL.map(|op| {
            Arc::from(vec![
                KeyValue::new("juiz.process.id", id_str.clone()),
                KeyValue::new("juiz.process.operation", op.as_str()),
            ])
        });
        let mut attributes = vec![
            KeyValue::new("juiz.process.id", id_str),
            KeyValue::new("juiz.process.type_name", manifest.type_name.clone()),
            KeyValue::new("juiz.process.class", id.class_name.clone()),
            KeyValue::new("juiz.process.language", manifest.language.clone()),
        ];
        if manifest.composition.is_some() {
            attributes.push(KeyValue::new("juiz.process.composite", true));
        }
        if let (Some(c), Some(t)) = (&manifest.container_name, &manifest.container_type) {
            let cid: String = juiz_sdk::prelude::ContainerIdentifier {
                broker_name: id.broker_name.clone(),
                broker_type_name: id.broker_type_name.clone(),
                namespace: id.namespace.clone(),
                name: c.clone(),
                type_name: t.clone(),
                class_name: "container".to_owned(),
            }
            .into();
            attributes.push(KeyValue::new("juiz.container.id", cid));
        }
        ProcessSpanInfo {
            names,
            attributes,
            metric_attributes,
            topic: None,
        }
    }

    /// Topic の Process の span の名前と属性 (§6.4)。`topic_name` はネームスペースを含む Topic の名前
    pub fn new_topic(topic_name: &str) -> Self {
        ProcessSpanInfo {
            names: ProcessOperation::ALL.map(|_| Cow::Borrowed("")),
            attributes: Vec::new(),
            metric_attributes: ProcessOperation::ALL.map(|_| Arc::from(Vec::new())),
            topic: Some(TopicSpanInfo {
                publish: Cow::Owned(format!("topic.publish {topic_name}")),
                receive: Cow::Owned(format!("topic.receive {topic_name}")),
                attributes: messaging_attributes(topic_name),
                metric_attributes: [KeyValue::new(
                    "messaging.destination.name",
                    topic_name.to_owned(),
                )],
            }),
        }
    }

    fn key(&self) -> usize {
        self as *const Self as usize
    }

    /// 今このスレッドでこの Process の span を持っていれば、印を足す (§6.2)
    pub fn mark(&self, mark: ProcessMark) {
        if CURRENT_PROCESS.with(|c| c.get()) != self.key() || !tracing_here() {
            return;
        }
        Context::map_current(|cx| {
            let s = cx.span();
            if s.is_recording() {
                s.set_attribute(KeyValue::new(mark.key(), true));
            }
        });
    }
}

/// Process の span と、`juiz.process.duration` の計測 (§6.2・§8.2)。落とすと閉じる
pub struct ProcessSpan {
    span: Option<ActiveSpan>,
    metric: Option<ProcessMetric>,
    /// CURRENT_PROCESS を書き換えたとき、前の値 (終わったら戻す)
    prev: Option<usize>,
}

struct ActiveSpan {
    cx: Context,
    /// Topic の publish の span のとき、外側の受け手の数 (終わったら戻す)
    deliveries_prev: Option<i64>,
    _guard: ContextGuard,
}

struct ProcessMetric {
    start: Instant,
    attributes: Arc<[KeyValue]>,
    error: RefCell<Option<Cow<'static, str>>>,
}

impl ProcessSpan {
    fn none() -> Self {
        ProcessSpan {
            span: None,
            metric: None,
            prev: None,
        }
    }

    #[cfg(test)]
    pub(super) fn is_none_for_test(&self) -> bool {
        self.span.is_none()
    }

    #[cfg(test)]
    pub(super) fn has_metric_for_test(&self) -> bool {
        self.metric.is_some()
    }

    /// 失敗を span に書く (§6.1)。成功なら何もしない
    pub fn record<T>(&self, result: &JuizResult<T>) {
        let Err(e) = result else {
            return;
        };
        if let Some(m) = &self.metric {
            *m.error.borrow_mut() = Some(error_type(e));
        }
        let Some(a) = &self.span else {
            return;
        };
        let s = a.cx.span();
        if !s.is_recording() {
            return;
        }
        s.set_attribute(KeyValue::new("error.type", error_type(e)));
        s.set_status(Status::error(e.to_string()));
    }
}

impl Drop for ProcessSpan {
    fn drop(&mut self) {
        if let Some(a) = &self.span {
            let s = a.cx.span();
            if let Some(prev) = a.deliveries_prev {
                let n = TOPIC_DELIVERIES.with(|c| c.replace(prev));
                if s.is_recording() {
                    s.set_attribute(KeyValue::new("messaging.destination.subscription.count", n));
                }
            }
            s.end();
        }
        if let Some(m) = &self.metric {
            let seconds = m.start.elapsed().as_secs_f64();
            with_instruments(|i| {
                metrics::record_duration(
                    &i.process_duration,
                    seconds,
                    &m.attributes,
                    m.error.borrow_mut().take(),
                )
            });
        }
        if let Some(prev) = self.prev {
            CURRENT_PROCESS.with(|c| c.set(prev));
        }
        // span の _guard を落とすと、前の Context に戻る
    }
}

/// `JuizError` なら変種の名前、ほかは `_OTHER` (§6.1)
pub(super) fn error_type(e: &anyhow::Error) -> Cow<'static, str> {
    match e.downcast_ref::<JuizError>() {
        Some(j) => {
            let d = format!("{j:?}");
            let end = d
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(d.len());
            Cow::Owned(d[..end].to_owned())
        }
        None => Cow::Borrowed("_OTHER"),
    }
}

pub(super) fn process_span(info: &ProcessSpanInfo, op: ProcessOperation) -> ProcessSpan {
    let tracing = tracing_here();
    let metering = metering();
    if !tracing && !metering {
        return ProcessSpan::none();
    }
    let key = info.key();
    let prev = CURRENT_PROCESS.with(|c| c.get());
    if prev == key {
        // 同じ Process の別の入口の中 (execute → invoke → call など)。外側の span 1 つにする (§6.2)。
        // 時間も外側で 1 回だけ数える (§8.2)
        return ProcessSpan::none();
    }
    // Topic の span は push_by だけ (Topic の中の call などは push_by の span に含める)
    if info.topic.is_some() && op != ProcessOperation::PushBy {
        return ProcessSpan::none();
    }
    // Topic なら publish か receive か (§6.4)。印は span を作らなくても 1 度で消す
    let receiving = info.topic.is_some() && TOPIC_RECEIVING.with(|r| r.replace(false));
    if let (Some(t), false) = (&info.topic, receiving) {
        with_instruments(|i| i.topic_publish.add(1, &t.metric_attributes));
    }
    let span = if tracing {
        start_process_span(info, op, receiving)
    } else {
        None
    };
    // Process の時間 (§8.2)。Topic の Process は数えない (juiz.topic.publish で数える)
    let metric = (metering && info.topic.is_none()).then(|| ProcessMetric {
        start: Instant::now(),
        attributes: info.metric_attributes[op.index()].clone(),
        error: RefCell::new(None),
    });
    if span.is_none() && metric.is_none() {
        return ProcessSpan::none();
    }
    CURRENT_PROCESS.with(|c| c.set(key));
    ProcessSpan {
        span,
        metric,
        prev: Some(prev),
    }
}

fn start_process_span(
    info: &ProcessSpanInfo,
    op: ProcessOperation,
    receiving: bool,
) -> Option<ActiveSpan> {
    let tracer = current_tracer()?;
    let parent = Context::current();
    // (span の名前, 種類, Topic の publish か)
    let (name, kind, publish) = match &info.topic {
        None => (info.names[op.index()].clone(), SpanKind::Internal, false),
        Some(t) if receiving => (t.receive.clone(), SpanKind::Consumer, false),
        Some(t) => (t.publish.clone(), SpanKind::Producer, true),
    };
    let mut builder = tracer.span_builder(name).with_kind(kind);
    // Topic から配られた受け手なら、Topic の span への link (§6.4)
    let pending = PENDING_LINK.with(|l| l.borrow_mut().take());
    let pending_attributes = match pending {
        Some((sc, attrs)) => {
            builder = builder.with_links(vec![Link::with_context(sc)]);
            Some(attrs)
        }
        None => None,
    };
    let mut span = tracer.build_with_context(builder, &parent);
    // 属性はサンプルした span にだけ付ける (§10.1)
    if span.is_recording() {
        match &info.topic {
            None => {
                span.set_attributes(info.attributes.iter().cloned());
                span.set_attribute(KeyValue::new("juiz.process.operation", op.as_str()));
            }
            Some(t) => {
                span.set_attributes(t.attributes.iter().cloned());
                span.set_attribute(KeyValue::new(
                    "messaging.operation.type",
                    if publish { "send" } else { "receive" },
                ));
            }
        }
        if let Some(attrs) = pending_attributes {
            span.set_attributes(attrs);
        }
    }
    let cx = parent.with_span(span);
    let guard = cx.clone().attach();
    let deliveries_prev = publish.then(|| TOPIC_DELIVERIES.with(|c| c.replace(0)));
    Some(ActiveSpan {
        cx,
        deliveries_prev,
        _guard: guard,
    })
}

/// EC の中の印。落とすと戻る
pub struct EcScope {
    _not_send: PhantomData<*const ()>,
}

impl Drop for EcScope {
    fn drop(&mut self) {
        EC_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

pub(super) fn ec_scope() -> EcScope {
    EC_DEPTH.with(|d| d.set(d.get() + 1));
    EcScope {
        _not_send: PhantomData,
    }
}

/// Connection の向き (§6.3・§6.4)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionRole {
    /// Process から Process へ
    Normal,
    /// Process から Topic へ (publish)。span を作らない
    ToTopic,
    /// Topic から受け手の Process へ。受け手を新しいトレースの根にして link を付ける
    FromTopic,
}

/// Connection ごとに 1 度だけ作る span の名前と属性 (§6.3)
#[derive(Debug, Clone)]
pub struct ConnectionSpanInfo {
    role: ConnectionRole,
    /// Push・Apply の接続か (Pull の接続は送る側で span を作らない)
    pushes: bool,
    names: [Cow<'static, str>; 2],
    attributes: Vec<KeyValue>,
    /// Topic から受け手へ配るとき、受け手の Process の span に足す属性 (§6.4)
    delivery_attributes: Vec<KeyValue>,
}

/// 接続の名前に使う Process の名前。コンテナの Process は `<コンテナ>.<名前>` (§6.2 と同じ)
fn process_display(id: &ProcessIdentifier) -> String {
    match &id.container_name {
        Some(c) => format!("{c}.{}", id.name),
        None => id.name.clone(),
    }
}

/// Topic の Process の ID か (Topic の Process は型の名前が `topic`)
fn is_topic(id: &ProcessIdentifier) -> bool {
    id.type_name == "topic"
}

impl ConnectionSpanInfo {
    pub fn new(profile: &ConnectionProfile) -> Self {
        let src = &profile.source_process_id;
        let dst = &profile.destination_process_id;
        let role = if is_topic(dst) {
            ConnectionRole::ToTopic
        } else if is_topic(src) {
            ConnectionRole::FromTopic
        } else {
            ConnectionRole::Normal
        };
        let name = format!(
            "{}->{}.{}",
            process_display(src),
            process_display(dst),
            profile.arg_name
        );
        let names = [ConnectionOperation::Push, ConnectionOperation::Pull]
            .map(|op| Cow::Owned(format!("connection.{} {name}", op.as_str())));
        let type_name = match profile.connection_type {
            ConnectionType::Push => "push",
            ConnectionType::Pull => "pull",
            ConnectionType::Apply => "apply",
            ConnectionType::Unknown => "unknown",
        };
        let id: String =
            ConnectionIdentifier::new(src.clone(), &profile.arg_name, dst.clone()).into();
        let attributes = vec![
            KeyValue::new("juiz.connection.id", id),
            KeyValue::new("juiz.connection.type", type_name),
            KeyValue::new("juiz.connection.source.id", src.to_string()),
            KeyValue::new("juiz.connection.destination.id", dst.to_string()),
            KeyValue::new("juiz.connection.arg_name", profile.arg_name.clone()),
        ];
        let delivery_attributes = if role == ConnectionRole::FromTopic {
            let mut v = messaging_attributes(&juiz_sdk::identifier::join_namespace(
                &src.namespace,
                &src.name,
            ));
            v.push(KeyValue::new("messaging.operation.type", "process"));
            v
        } else {
            Vec::new()
        };
        ConnectionSpanInfo {
            role,
            pushes: profile.connection_type != ConnectionType::Pull,
            names,
            attributes,
            delivery_attributes,
        }
    }
}

/// Connection の span。落とすと閉じる
pub struct ConnectionSpan {
    active: Option<ActiveConnection>,
}

enum ActiveConnection {
    Span {
        cx: Context,
        _guard: ContextGuard,
    },
    /// Topic から受け手へ配っている間 (新しいトレースの根にするため、空の Context を置いている)
    Delivery {
        _guard: ContextGuard,
    },
}

impl ConnectionSpan {
    fn none() -> Self {
        ConnectionSpan { active: None }
    }

    fn recording_span(&self) -> Option<opentelemetry::trace::SpanRef<'_>> {
        match &self.active {
            Some(ActiveConnection::Span { cx, .. }) => {
                let s = cx.span();
                s.is_recording().then_some(s)
            }
            _ => None,
        }
    }

    /// 失敗を span に書く (§6.1)。成功なら何もしない
    pub fn record<T>(&self, result: &JuizResult<T>) {
        let Err(e) = result else {
            return;
        };
        if let Some(s) = self.recording_span() {
            s.set_attribute(KeyValue::new("error.type", error_type(e)));
            s.set_status(Status::error(e.to_string()));
        }
    }

    /// 接続の case に合わず、値を流さなかった (§6.3 の `juiz.connection.case_matched = false`)
    pub fn case_unmatched(&self) {
        if let Some(s) = self.recording_span() {
            s.set_attribute(KeyValue::new("juiz.connection.case_matched", false));
        }
    }
}

impl Drop for ConnectionSpan {
    fn drop(&mut self) {
        match &self.active {
            Some(ActiveConnection::Span { cx, .. }) => cx.span().end(),
            Some(ActiveConnection::Delivery { .. }) => {
                // 受け手が使わなかった link (受け手が Process の span を作らなかったとき) を残さない
                PENDING_LINK.with(|l| l.borrow_mut().take());
            }
            None => {}
        }
        // _guard を落とすと、前の Context に戻る
    }
}

pub(super) fn connection_span(
    info: &ConnectionSpanInfo,
    op: ConnectionOperation,
) -> ConnectionSpan {
    if !tracing_here() {
        return ConnectionSpan::none();
    }
    match (info.role, op) {
        // publish の span を publish した Process の子にする (§6.4)
        (ConnectionRole::ToTopic, ConnectionOperation::Push) => ConnectionSpan::none(),
        (ConnectionRole::FromTopic, ConnectionOperation::Push) => topic_delivery(info),
        (_, ConnectionOperation::Push) if !info.pushes => ConnectionSpan::none(),
        _ => {
            let Some(tracer) = current_tracer() else {
                return ConnectionSpan::none();
            };
            let parent = Context::current();
            let mut span = tracer.build_with_context(
                tracer
                    .span_builder(info.names[op.index()].clone())
                    .with_kind(SpanKind::Internal),
                &parent,
            );
            if span.is_recording() {
                span.set_attributes(info.attributes.iter().cloned());
            }
            let cx = parent.with_span(span);
            let guard = cx.clone().attach();
            ConnectionSpan {
                active: Some(ActiveConnection::Span { cx, _guard: guard }),
            }
        }
    }
}

/// Topic から受け手へ配る (§6.4)。受け手の Process の span を新しいトレースの根にし、
/// 今の Topic の span への link を付ける
fn topic_delivery(info: &ConnectionSpanInfo) -> ConnectionSpan {
    TOPIC_DELIVERIES.with(|c| c.set(c.get() + 1));
    let sc = Context::map_current(|cx| cx.span().span_context().clone());
    if !sc.is_valid() {
        return ConnectionSpan::none();
    }
    PENDING_LINK.with(|l| *l.borrow_mut() = Some((sc, info.delivery_attributes.clone())));
    let guard = Context::new().attach();
    ConnectionSpan {
        active: Some(ActiveConnection::Delivery { _guard: guard }),
    }
}

/// Topic の受け取りの印。落とすと戻る
pub struct TopicReceive {
    active: bool,
    _not_send: PhantomData<*const ()>,
}

impl Drop for TopicReceive {
    fn drop(&mut self) {
        if self.active {
            TOPIC_RECEIVING.with(|r| r.set(false));
        }
    }
}

pub(super) fn topic_receive() -> TopicReceive {
    // publish の回数 (§8.2) を数えるときも、publish と receive を見分ける
    let active = tracing_here() || metering();
    if active {
        TOPIC_RECEIVING.with(|r| r.set(true));
    }
    TopicReceive {
        active,
        _not_send: PhantomData,
    }
}

pub(super) fn topic_forwarded() {
    if tracing_here() {
        TOPIC_DELIVERIES.with(|c| c.set(c.get() + 1));
    }
}

pub(super) fn topic_event(event: TopicEvent, topic_name: &str, subscriber: &dyn std::fmt::Display) {
    metrics::topic_event(event, topic_name, subscriber);
    if !tracing_here() {
        return;
    }
    Context::map_current(|cx| {
        let s = cx.span();
        if s.is_recording() {
            s.add_event(
                event.name(),
                vec![KeyValue::new(
                    "juiz.topic.subscriber.id",
                    subscriber.to_string(),
                )],
            );
        }
    });
}

/// スレッドをまたいで運ぶ文脈 (§7.6)。渡す側で [`TraceContext::current`] を取り、
/// 受ける側のスレッドで [`TraceContext::attach`] する
#[derive(Debug, Clone, Default)]
pub struct TraceContext(Option<Context>);

impl TraceContext {
    /// 今のスレッドの文脈。OTel を使っていなければ空
    pub fn current() -> Self {
        if TRACING.load(Ordering::Acquire) {
            TraceContext(Some(Context::current()))
        } else {
            TraceContext(None)
        }
    }

    /// ブローカーの要求 (HTTP のヘッダなど) から `traceparent`・`tracestate` を読む (§7.1)。
    ///
    /// 無い・壊れている・OTel を使っていないときは空 (受け手は新しい根にする)。壊れていたら debug のログを出す
    pub fn extract<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Self {
        if !TRACING.load(Ordering::Acquire) {
            return TraceContext(None);
        }
        let Some(traceparent) = get(TRACEPARENT) else {
            return TraceContext(None);
        };
        let ex = FnExtractor {
            traceparent,
            tracestate: get(TRACESTATE),
        };
        let cx = TraceContextPropagator::new().extract_with_context(&Context::new(), &ex);
        if cx.span().span_context().is_valid() {
            TraceContext(Some(cx))
        } else {
            log::debug!("ignored a broken traceparent ({traceparent:?})");
            TraceContext(None)
        }
    }

    /// この文脈の span を `traceparent`・`tracestate` にして `set(名前, 値)` に渡す (§7.1)。
    /// 言語の SDK の中へ文脈を渡すときに使う (§6.7、Step 8)。
    /// 空・span が無い (EC の下で span を作らないときなど) ときは何も渡さない。
    /// サンプルしない文脈でも書く。`ec_spans: overrun` の周期の中では、サンプルの印を 0 にして渡す (§6.5)
    pub fn inject(&self, set: impl FnMut(&str, String)) {
        if let Some(cx) = &self.0 {
            if cx.span().span_context().is_valid() {
                inject_context(cx, set);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn is_empty_for_test(&self) -> bool {
        self.0.is_none()
    }

    /// このスレッドの文脈にする。戻り値を落とすと前の文脈に戻る
    pub fn attach(self) -> TraceContextGuard {
        TraceContextGuard(self.0.map(|cx| cx.attach()))
    }
}

/// [`TraceContext::attach`] の戻り値
pub struct TraceContextGuard(#[allow(dead_code)] Option<ContextGuard>);

const TRACEPARENT: &str = "traceparent";
const TRACESTATE: &str = "tracestate";

/// 読んだヘッダを TraceContextPropagator に渡す
struct FnExtractor<'a> {
    traceparent: &'a str,
    tracestate: Option<&'a str>,
}

impl Extractor for FnExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        match key {
            TRACEPARENT => Some(self.traceparent),
            TRACESTATE => self.tracestate,
            _ => None,
        }
    }

    fn keys(&self) -> Vec<&str> {
        match self.tracestate {
            Some(_) => vec![TRACEPARENT, TRACESTATE],
            None => vec![TRACEPARENT],
        }
    }
}

/// TraceContextPropagator の書き出しを呼んだ側の関数に渡す
struct FnInjector<F: FnMut(&str, String)>(F);

impl<F: FnMut(&str, String)> Injector for FnInjector<F> {
    fn set(&mut self, key: &str, value: String) {
        (self.0)(key, value)
    }
}

/// ブローカーの CLIENT・SERVER の span (§6.6) と、`juiz.broker.request.duration` の計測 (§8.2)。落とすと閉じる
pub struct BrokerSpan {
    active: Option<(Context, ContextGuard)>,
    metric: Option<BrokerMetric>,
}

struct BrokerMetric {
    start: Instant,
    attributes: Vec<KeyValue>,
    error: RefCell<Option<Cow<'static, str>>>,
}

impl BrokerSpan {
    fn none() -> Self {
        BrokerSpan {
            active: None,
            metric: None,
        }
    }

    /// 失敗を span に書く (§6.1)。成功なら何もしない
    pub fn record<T>(&self, result: &JuizResult<T>) {
        let Err(e) = result else {
            return;
        };
        if let Some(m) = &self.metric {
            *m.error.borrow_mut() = Some(error_type(e));
        }
        let Some((cx, _)) = &self.active else {
            return;
        };
        let s = cx.span();
        if s.is_recording() {
            s.set_attribute(KeyValue::new("error.type", error_type(e)));
            s.set_status(Status::error(e.to_string()));
        }
    }

    /// この span の文脈を `traceparent`・`tracestate` にして `set(名前, 値)` に渡す (§7.1)。
    /// サンプルしない文脈でも書く。span が無い (有効にしていない・EC の中) ときは何も渡さない。
    /// `ec_spans: overrun` の周期の中では、サンプルの印を 0 にして渡す (§6.5)
    pub fn inject(&self, set: impl FnMut(&str, String)) {
        if let Some((cx, _)) = &self.active {
            inject_context(cx, set);
        }
    }
}

/// `cx` の span の文脈を `traceparent`・`tracestate` にして `set(名前, 値)` に渡す。
/// span が無効なら何も渡さない。`ec_spans: overrun` の周期の中では、サンプルの印を 0 にする (§6.5)
fn inject_context(cx: &Context, mut set: impl FnMut(&str, String)) {
    if EC_CYCLE.with(|c| c.get()) == CycleMode::Overrun {
        let sc = cx.span().span_context().clone();
        let unsampled = SpanContext::new(
            sc.trace_id(),
            sc.span_id(),
            sc.trace_flags().with_sampled(false),
            false,
            sc.trace_state().clone(),
        );
        let cx = Context::new().with_remote_span_context(unsampled);
        TraceContextPropagator::new().inject_context(&cx, &mut FnInjector(&mut set));
    } else {
        TraceContextPropagator::new().inject_context(cx, &mut FnInjector(&mut set));
    }
}

impl Drop for BrokerSpan {
    fn drop(&mut self) {
        if let Some((cx, _)) = &self.active {
            cx.span().end();
        }
        if let Some(m) = &self.metric {
            let seconds = m.start.elapsed().as_secs_f64();
            with_instruments(|i| {
                metrics::record_duration(
                    &i.broker_duration,
                    seconds,
                    &m.attributes,
                    m.error.borrow_mut().take(),
                )
            });
        }
        // ContextGuard を落とすと、前の Context に戻る
    }
}

/// §6.6 の属性のうち、呼ぶ側・受ける側で同じもの
fn broker_attributes(req: &BrokerRequest, rpc_method: String) -> Vec<KeyValue> {
    let mut v = vec![
        KeyValue::new("rpc.system.name", "juiz"),
        KeyValue::new("rpc.method", rpc_method),
        KeyValue::new("juiz.broker.type", req.broker_type.to_owned()),
        KeyValue::new("juiz.broker.method", req.method.as_str()),
    ];
    if let Some(id) = req.identifier {
        v.push(KeyValue::new("juiz.target.id", id.to_owned()));
    }
    v
}

fn start_broker_span(
    tracer: &SdkTracer,
    name: String,
    kind: SpanKind,
    parent: Context,
    attributes: impl FnOnce() -> Vec<KeyValue>,
) -> (Context, ContextGuard) {
    let mut span = tracer.build_with_context(tracer.span_builder(name).with_kind(kind), &parent);
    // 属性はサンプルした span にだけ付ける (§10.1)
    if span.is_recording() {
        span.set_attributes(attributes());
    }
    let cx = parent.with_span(span);
    let guard = cx.clone().attach();
    (cx, guard)
}

fn broker_metric(rpc_method: String, broker_type: &str, side: BrokerSide) -> BrokerMetric {
    BrokerMetric {
        start: Instant::now(),
        attributes: metrics::broker_attributes(rpc_method, broker_type, side),
        error: RefCell::new(None),
    }
}

pub(super) fn broker_client_span(req: &BrokerRequest, server: Option<(&str, u16)>) -> BrokerSpan {
    let tracing = tracing_here();
    let metering = metering();
    if !tracing && !metering {
        return BrokerSpan::none();
    }
    // 呼ぶ側が送る要求の名前は juiz が決めたものなので、そのまま使う
    let method = format!("{}/{}", req.class_name, req.function_name);
    let active = tracing.then(current_tracer).flatten().map(|tracer| {
        start_broker_span(
            &tracer,
            method.clone(),
            SpanKind::Client,
            Context::current(),
            || {
                let mut v = broker_attributes(req, method.clone());
                if let Some((host, port)) = server {
                    v.push(KeyValue::new("server.address", host.to_owned()));
                    v.push(KeyValue::new("server.port", port as i64));
                }
                v
            },
        )
    });
    let metric = metering.then(|| broker_metric(method, req.broker_type, BrokerSide::Client));
    BrokerSpan { active, metric }
}

pub(super) fn broker_server_span(
    req: &BrokerRequest,
    known: impl FnOnce() -> bool,
    remote: TraceContext,
) -> BrokerSpan {
    let tracing = tracing_here();
    let metering = metering();
    if !tracing && !metering {
        return BrokerSpan::none();
    }
    let method = format!("{}/{}", req.class_name, req.function_name);
    // 振り分けの表に無い名前は、数が限られないので span の名前・rpc.method に使わない (semconv 1.42.0 の _OTHER)
    let (name, rpc_method, original) = if known() {
        (method.clone(), method, None)
    } else {
        ("juiz".to_owned(), "_OTHER".to_owned(), Some(method))
    };
    let metric =
        metering.then(|| broker_metric(rpc_method.clone(), req.broker_type, BrokerSide::Server));
    let active = tracing.then(current_tracer).flatten().map(|tracer| {
        // 届いた文脈が無ければ新しい根。受けたスレッドに残っている文脈は使わない
        let parent = remote.0.unwrap_or_default();
        start_broker_span(&tracer, name, SpanKind::Server, parent, || {
            let mut v = broker_attributes(req, rpc_method);
            if let Some(o) = original {
                v.push(KeyValue::new("rpc.method_original", o));
            }
            v
        })
    });
    BrokerSpan { active, metric }
}
