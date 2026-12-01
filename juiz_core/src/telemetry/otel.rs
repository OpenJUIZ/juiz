//! feature `otel` のときの中身 (docs/spec/telemetry.md §3〜§6、§10)

use std::borrow::Cow;
use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use opentelemetry::trace::{
    Span as _, SpanKind, Status, TraceContextExt, Tracer as _, TracerProvider as _,
};
use opentelemetry::{Context, ContextGuard, InstrumentationScope, KeyValue};
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{Sampler, SdkTracer, SdkTracerProvider, SpanData, SpanExporter};
use opentelemetry_sdk::Resource;

use super::{ProcessMark, ProcessOperation, Protocol, ResourceInfo, TelemetrySettings};
use crate::prelude::*;
use juiz_sdk::anyhow;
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
    provider: SdkTracerProvider,
    /// gRPC (tonic)・HTTP (hyper) の exporter は tokio の上で動く。System の runtime とは分けて持つ
    runtime: Option<tokio::runtime::Runtime>,
}

thread_local! {
    /// このスレッドで今 span を持っている Process (ProcessSpanInfo の番地)。0 なら無い
    static CURRENT_PROCESS: Cell<usize> = const { Cell::new(0) };
    /// EC の中か (入れ子の数)
    static EC_DEPTH: Cell<u32> = const { Cell::new(0) };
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
    if !s.traces {
        // Step 1 で送るのはトレースだけ。メトリクス (Step 5)・ログ (Step 6) は後から
        log::info!("option.telemetry.traces is false. No span is sent.");
        return;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("juiz_otel")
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
    let exporter = {
        let _g = runtime.enter();
        build_exporter(s)
    };
    let exporter = match exporter {
        Ok(e) => e,
        Err(e) => {
            log::warn!("OpenTelemetry is disabled: failed to create the OTLP exporter ({e}).");
            return;
        }
    };
    let exporter = JuizExporter {
        inner: exporter,
        handle: runtime.handle().clone(),
        last_warned: Mutex::new(None),
    };
    let sampler = Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(s.sample_ratio)));
    let provider = SdkTracerProvider::builder()
        .with_sampler(sampler)
        .with_resource(resource(info))
        .with_batch_exporter(exporter)
        .build();
    install_tracer_provider(provider.clone());
    log::info!(
        "OpenTelemetry traces are sent to {} by {} as service.name={}.",
        s.endpoint
            .as_deref()
            .unwrap_or("the endpoint of OTEL_EXPORTER_OTLP_* or the default"),
        effective_protocol(s.protocol).as_str(),
        info.service_name
    );
    *active = Some(Active {
        provider,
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
    let started = Instant::now();
    if let Err(e) = a.provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT) {
        log::warn!("OpenTelemetry: some spans may not be sent ({e}).");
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

/// Process ごとに 1 度だけ作る span の名前と属性 (§6.2)。呼び出しのたびに文字列を組み立てない
#[derive(Debug)]
pub struct ProcessSpanInfo {
    names: [Cow<'static, str>; 5],
    attributes: Vec<KeyValue>,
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
        ProcessSpanInfo { names, attributes }
    }

    fn key(&self) -> usize {
        self as *const Self as usize
    }

    /// 今このスレッドでこの Process の span を持っていれば、印を足す (§6.2)
    pub fn mark(&self, mark: ProcessMark) {
        if CURRENT_PROCESS.with(|c| c.get()) != self.key() {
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

/// Process の span。落とすと閉じる
pub struct ProcessSpan {
    active: Option<ActiveSpan>,
}

struct ActiveSpan {
    cx: Context,
    prev: usize,
    _guard: ContextGuard,
}

impl ProcessSpan {
    fn none() -> Self {
        ProcessSpan { active: None }
    }

    #[cfg(test)]
    pub(super) fn is_none_for_test(&self) -> bool {
        self.active.is_none()
    }

    /// 失敗を span に書く (§6.1)。成功なら何もしない
    pub fn record<T>(&self, result: &JuizResult<T>) {
        let (Some(a), Err(e)) = (&self.active, result) else {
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
        if let Some(a) = &self.active {
            a.cx.span().end();
            CURRENT_PROCESS.with(|c| c.set(a.prev));
        }
        // _guard を落とすと、前の Context に戻る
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
    if !TRACING.load(Ordering::Acquire) || EC_DEPTH.with(|d| d.get()) > 0 {
        return ProcessSpan::none();
    }
    let key = info.key();
    let prev = CURRENT_PROCESS.with(|c| c.get());
    if prev == key {
        // 同じ Process の別の入口の中 (execute → invoke → call など)。外側の span 1 つにする (§6.2)
        return ProcessSpan::none();
    }
    let tracer = match TRACER.read() {
        Ok(g) => match g.as_ref() {
            Some(t) => t.clone(),
            None => return ProcessSpan::none(),
        },
        Err(_) => return ProcessSpan::none(),
    };
    let parent = Context::current();
    let mut span = tracer.build_with_context(
        tracer
            .span_builder(info.names[op.index()].clone())
            .with_kind(SpanKind::Internal),
        &parent,
    );
    // 属性はサンプルした span にだけ付ける (§10.1)
    if span.is_recording() {
        span.set_attributes(info.attributes.iter().cloned());
        span.set_attribute(KeyValue::new("juiz.process.operation", op.as_str()));
    }
    let cx = parent.with_span(span);
    let guard = cx.clone().attach();
    CURRENT_PROCESS.with(|c| c.set(key));
    ProcessSpan {
        active: Some(ActiveSpan {
            cx,
            prev,
            _guard: guard,
        }),
    }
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
