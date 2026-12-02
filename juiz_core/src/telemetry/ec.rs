//! EC の周期の span とメトリクス (docs/spec/telemetry.md §6.5・§8.2)。feature `otel` のときだけ
//!
//! - 周期ごとに [`EcCycleObserver::cycle`] が呼ばれる (`ExecutionContextCore::svc`)。前後で時刻を測り、
//!   メトリクス (周期・処理の時間・遅れ・超過) に足し込む。
//! - `ec_spans` が `overrun`・`all` なら、周期を `ec.cycle <EC の名前>` の span (トレースの根) にし、
//!   その中では EC の下でも Process などの span を作る。
//! - `overrun` では [`EcSpanProcessor`] が周期の span と、その中で閉じた span を箱に溜め、
//!   根が `juiz.ec.overrun = true` で閉じたときだけ後ろへ流す。箱はスレッドごと (EC ごとにスレッドが 1 つ)。

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use opentelemetry::trace::{
    Link, SpanId, SpanKind, TraceContextExt, TraceId, TraceState, Tracer as _,
};
use opentelemetry::{Context, KeyValue, Value as OtelValue};
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{
    Sampler, SamplingDecision, SamplingResult, ShouldSample, Span, SpanData, SpanProcessor,
};
use opentelemetry_sdk::Resource;

use super::metrics::{metering, with_instruments};
use super::otel::{current_tracer_for_ec, tracing_on, EC_CYCLE};
use super::{EcCycleObserver, EcSchedule, EcSpans};

/// 1 周期に溜める span の上限 (§6.5)
const MAX_SPANS_PER_CYCLE: usize = 1024;

/// 今の周期の span の扱い (スレッドごと)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CycleMode {
    /// 周期の span の中ではない
    None,
    /// `ec_spans: overrun` の周期の中
    Overrun,
    /// `ec_spans: all` の周期の中
    All,
}

/// conf の `ec_spans` (§4.1)。既定は overrun
static EC_SPANS: AtomicU8 = AtomicU8::new(1);

/// `ec_spans` を決める。System の起動 (§4.6) が呼ぶ。テストでも使う
pub fn set_ec_spans(v: EcSpans) {
    EC_SPANS.store(
        match v {
            EcSpans::Off => 0,
            EcSpans::Overrun => 1,
            EcSpans::All => 2,
        },
        Ordering::Release,
    );
}

fn ec_spans() -> EcSpans {
    match EC_SPANS.load(Ordering::Acquire) {
        0 => EcSpans::Off,
        2 => EcSpans::All,
        _ => EcSpans::Overrun,
    }
}

thread_local! {
    /// 次に作る span を必ずサンプルする (overrun の周期の根)
    static FORCE_SAMPLE: Cell<bool> = const { Cell::new(false) };
    /// overrun の周期の箱。根の span の ID と、溜めた span
    static CYCLE_BOX: RefCell<CycleBox> = const { RefCell::new(CycleBox { root: None, spans: Vec::new(), dropped: 0 }) };
}

struct CycleBox {
    root: Option<SpanId>,
    /// 使い回す (周期ごとに割り当てない)
    spans: Vec<SpanData>,
    dropped: u64,
}

/// juiz の sampler。`ec_spans: overrun` の周期の根は `sample_ratio` を見ずにサンプルする (§6.5)。
/// ほかは中の sampler (ParentBased + TraceIdRatioBased) に従う
#[derive(Debug, Clone)]
pub struct JuizSampler {
    inner: Sampler,
}

impl JuizSampler {
    pub fn new(inner: Sampler) -> Self {
        JuizSampler { inner }
    }
}

impl ShouldSample for JuizSampler {
    fn should_sample(
        &self,
        parent_context: Option<&Context>,
        trace_id: TraceId,
        name: &str,
        span_kind: &SpanKind,
        attributes: &[KeyValue],
        links: &[Link],
    ) -> SamplingResult {
        if FORCE_SAMPLE.with(|f| f.get()) {
            return SamplingResult {
                decision: SamplingDecision::RecordAndSample,
                attributes: Vec::new(),
                trace_state: TraceState::default(),
            };
        }
        self.inner
            .should_sample(parent_context, trace_id, name, span_kind, attributes, links)
    }
}

/// `ec_spans: overrun` の箱 (§6.5)。後ろの processor (BatchSpanProcessor など) の手前に挟む
#[derive(Debug)]
pub struct EcSpanProcessor<P: SpanProcessor> {
    inner: P,
}

impl<P: SpanProcessor> EcSpanProcessor<P> {
    pub fn new(inner: P) -> Self {
        EcSpanProcessor { inner }
    }
}

fn is_overrun(span: &SpanData) -> bool {
    span.attributes
        .iter()
        .any(|kv| kv.key.as_str() == "juiz.ec.overrun" && kv.value == OtelValue::Bool(true))
}

impl<P: SpanProcessor> SpanProcessor for EcSpanProcessor<P> {
    fn on_start(&self, span: &mut Span, cx: &Context) {
        self.inner.on_start(span, cx)
    }

    fn on_end(&self, span: SpanData) {
        // 箱が開いていなければ (overrun の周期の外) そのまま流す
        let forward = CYCLE_BOX.with(|b| {
            let mut b = b.borrow_mut();
            let Some(root) = b.root else {
                return Some(Ok(span));
            };
            if span.span_context.span_id() != root {
                if b.spans.len() < MAX_SPANS_PER_CYCLE {
                    b.spans.push(span);
                } else {
                    b.dropped += 1;
                }
                return None;
            }
            // 根が閉じた。超えた回だけ流し、ほかは捨てる
            b.root = None;
            let dropped = std::mem::take(&mut b.dropped);
            if is_overrun(&span) {
                let mut span = span;
                if dropped > 0 {
                    span.attributes
                        .push(KeyValue::new("juiz.ec.dropped_spans", dropped as i64));
                }
                Some(Err(span))
            } else {
                b.spans.clear();
                None
            }
        });
        match forward {
            None => {}
            Some(Ok(span)) => self.inner.on_end(span),
            Some(Err(root)) => {
                // 溜めた span を流してから根を流す。Vec は箱に戻して使い回す
                let mut spans = CYCLE_BOX.with(|b| std::mem::take(&mut b.borrow_mut().spans));
                for s in spans.drain(..) {
                    self.inner.on_end(s);
                }
                CYCLE_BOX.with(|b| b.borrow_mut().spans = spans);
                self.inner.on_end(root);
            }
        }
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource)
    }
}

/// EC ごとの名前と属性と、前の周期の開始時刻
struct EcObserver {
    span_name: String,
    /// span の属性 (`juiz.ec.id`・`juiz.ec.type_name`)
    span_attributes: Vec<KeyValue>,
    /// メトリクスの属性 (`juiz.ec.id`)
    metric_attributes: [KeyValue; 1],
    last_start: Mutex<Option<Instant>>,
}

pub(super) fn ec_cycle_observer(
    ec_id: &str,
    type_name: &str,
    name: &str,
) -> Option<Arc<dyn EcCycleObserver>> {
    Some(Arc::new(EcObserver {
        span_name: format!("ec.cycle {name}"),
        span_attributes: vec![
            KeyValue::new("juiz.ec.id", ec_id.to_owned()),
            KeyValue::new("juiz.ec.type_name", type_name.to_owned()),
        ],
        metric_attributes: [KeyValue::new("juiz.ec.id", ec_id.to_owned())],
        last_start: Mutex::new(None),
    }))
}

/// 周期の span を持っている間の印。落とすと span を閉じ、スレッドの印を戻す
struct CycleSpan {
    cx: Context,
    mode: CycleMode,
    prev_mode: CycleMode,
    _guard: opentelemetry::ContextGuard,
}

impl EcObserver {
    fn start_span(&self, mode: CycleMode, schedule: Option<EcSchedule>) -> Option<CycleSpan> {
        let tracer = current_tracer_for_ec()?;
        let builder = tracer
            .span_builder(self.span_name.clone())
            .with_kind(SpanKind::Internal);
        // overrun の根は sample_ratio を見ない (送るかどうかは超えたかで決める)
        if mode == CycleMode::Overrun {
            FORCE_SAMPLE.with(|f| f.set(true));
        }
        // トレースの根 (外から運ぶ文脈は無い、§7.6)
        let span = tracer.build_with_context(builder, &Context::new());
        FORCE_SAMPLE.with(|f| f.set(false));
        let cx = Context::new().with_span(span);
        {
            let s = cx.span();
            if s.is_recording() {
                s.set_attributes(self.span_attributes.iter().cloned());
                if let Some(sc) = schedule {
                    s.set_attribute(KeyValue::new(
                        "juiz.ec.rate.target",
                        1.0 / sc.period.as_secs_f64(),
                    ));
                }
            }
            if mode == CycleMode::Overrun && s.is_recording() {
                let id = s.span_context().span_id();
                CYCLE_BOX.with(|b| {
                    let mut b = b.borrow_mut();
                    b.root = Some(id);
                    b.spans.clear();
                    b.dropped = 0;
                });
            }
        }
        let prev_mode = EC_CYCLE.with(|c| c.replace(mode));
        let guard = cx.clone().attach();
        Some(CycleSpan {
            cx,
            mode,
            prev_mode,
            _guard: guard,
        })
    }
}

impl Drop for CycleSpan {
    fn drop(&mut self) {
        self.cx.span().end();
        if self.mode == CycleMode::Overrun {
            // processor が根を受け取らなかった (EcSpanProcessor を挟んでいない provider) ときも箱を閉じる
            CYCLE_BOX.with(|b| {
                let mut b = b.borrow_mut();
                b.root = None;
                b.spans.clear();
                b.dropped = 0;
            });
        }
        EC_CYCLE.with(|c| c.set(self.prev_mode));
    }
}

impl EcCycleObserver for EcObserver {
    fn cycle(&self, schedule: Option<EcSchedule>, body: &mut dyn FnMut()) {
        let tracing = tracing_on();
        let metering = metering();
        if !tracing && !metering {
            body();
            return;
        }
        let start = Instant::now();
        let mode = match (tracing, ec_spans()) {
            (false, _) | (_, EcSpans::Off) => CycleMode::None,
            (true, EcSpans::Overrun) => CycleMode::Overrun,
            (true, EcSpans::All) => CycleMode::All,
        };
        let span = match mode {
            CycleMode::None => None,
            m => self.start_span(m, schedule),
        };
        if span.is_none() {
            // `ec_spans: off`。EC の下では Process などの span を作らない (EC のスレッドの印が無くても)
            let _ec = super::ec_scope();
            body();
        } else {
            body();
        }
        let end = Instant::now();
        let execution = end.duration_since(start);
        // 予定の開始からの遅れと、次の予定の開始を過ぎたか (§6.5 の「超過」)
        let (lateness, overrun) = match schedule {
            Some(sc) => (
                Some(start.saturating_duration_since(sc.scheduled)),
                end > sc.scheduled + sc.period,
            ),
            None => (None, false),
        };
        let period = match self.last_start.lock() {
            Ok(mut g) => g.replace(start).map(|prev| start.duration_since(prev)),
            Err(_) => None,
        };
        if metering {
            let attrs = &self.metric_attributes;
            with_instruments(|i| {
                if let Some(p) = period {
                    i.ec_period.record(p.as_secs_f64(), attrs);
                }
                i.ec_execution.record(execution.as_secs_f64(), attrs);
                if let Some(l) = lateness {
                    i.ec_lateness.record(l.as_secs_f64(), attrs);
                }
                if overrun {
                    i.ec_overrun.add(1, attrs);
                }
                if let Some(sc) = schedule {
                    i.ec_rate_target
                        .record(1.0 / sc.period.as_secs_f64(), attrs);
                }
            });
        }
        if let Some(span) = span {
            let s = span.cx.span();
            if s.is_recording() {
                if let Some(l) = lateness {
                    s.set_attribute(KeyValue::new("juiz.ec.lateness", l.as_secs_f64()));
                }
                s.set_attribute(KeyValue::new("juiz.ec.overrun", overrun));
            }
            drop(span);
        }
    }
}
