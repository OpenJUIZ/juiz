//! ブローカー越しに OpenTelemetry のトレースの文脈が届くことの確認
//! (docs/spec/telemetry.md §6.6・§7.3・§11 の Step 4、issue #714)
//!
//! feature `otel` のときだけある。JZF1 フレームを使うブローカー (IPC・C ABI の tcptest・qmp・Zenoh・ros2) で走らせる。
//!
//! ```text
//! suite.root (テストが作る span)
//!   └ process/call CLIENT (呼ぶ側の BrokerProxy、フレームの trace に書く)
//!       └ process/call SERVER (受ける側、フレームの trace を読む)
//!           └ process.call otel_target0
//! ```

use std::sync::{Arc, Mutex};

use juiz_core::prelude::*;
use juiz_core::telemetry::opentelemetry::trace::{
    SpanKind, TraceContextExt, Tracer as _, TracerProvider as _,
};
use juiz_core::telemetry::opentelemetry::Context;
use juiz_core::telemetry::opentelemetry_sdk::error::OTelSdkResult;
use juiz_core::telemetry::opentelemetry_sdk::trace::{
    Sampler, SdkTracerProvider, SpanData, SpanExporter,
};
use juiz_core::telemetry::{install_tracer_provider, uninstall_tracer_provider};
use juiz_sdk::process_identifier::ProcessIdentifier;

/// 呼ばれる側の Process の名前
pub const TARGET_NAME: &str = "otel_target0";
const TARGET_TYPE: &str = "otel_suite_target";

/// provider は大域なので、同じテストバイナリの中で 1 つずつ動かす
static SERIAL: Mutex<()> = Mutex::new(());

/// 出た span を溜める exporter
#[derive(Debug, Clone, Default)]
pub struct Collector(pub Arc<Mutex<Vec<SpanData>>>);

impl SpanExporter for Collector {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        self.0.lock().unwrap().extend(batch);
        Ok(())
    }
}

fn target_body(_args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!(7).into())
}

/// 呼ばれる側の System に [`TARGET_NAME`] の Process を作る
pub fn setup_trace_target(system: &System) -> JuizResult<ProcessPtr> {
    let mut cb = system.core_broker().lock_mut()?;
    let worker = cb.worker_mut();
    let manifest = ProcessManifest::new(TARGET_TYPE).use_memo(false);
    let pf = process_factory_create(manifest, target_body)?;
    worker.store_mut().processes.register_factory(TARGET_TYPE, pf)?;
    worker.create_process_ref(&ProcessManifest::new(TARGET_TYPE).name(TARGET_NAME).use_memo(false))
}

/// provider を置いて f を動かし、出た span をすべて返す。f の失敗はそのまま返す
pub fn collect_spans<T>(f: impl FnOnce(&SdkTracerProvider) -> JuizResult<T>) -> JuizResult<(T, Vec<SpanData>)> {
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let c = Collector::default();
    let provider = SdkTracerProvider::builder()
        .with_sampler(Sampler::ParentBased(Box::new(Sampler::AlwaysOn)))
        .with_simple_exporter(c.clone())
        .build();
    install_tracer_provider(provider.clone());
    let r = f(&provider);
    uninstall_tracer_provider();
    let _ = provider.shutdown();
    let spans = c.0.lock().unwrap().clone();
    Ok((r?, spans))
}

fn find<'a>(spans: &'a [SpanData], name: &str, kind: SpanKind) -> &'a SpanData {
    spans
        .iter()
        .find(|s| s.name == name && s.span_kind == kind)
        .unwrap_or_else(|| {
            panic!(
                "{name} ({kind:?}) is not in {:?}",
                spans
                    .iter()
                    .map(|s| (s.name.to_string(), s.span_kind.clone()))
                    .collect::<Vec<_>>()
            )
        })
}

fn attr(s: &SpanData, key: &str) -> Option<String> {
    s.attributes
        .iter()
        .find(|kv| kv.key.as_str() == key)
        .map(|kv| kv.value.as_str().into_owned())
}

/// c が p の子 (同じトレースで、親が p)
pub fn assert_child(c: &SpanData, p: &SpanData) {
    assert_eq!(
        c.span_context.trace_id(),
        p.span_context.trace_id(),
        "{} in the trace of {}",
        c.name,
        p.name
    );
    assert_eq!(c.parent_span_id, p.span_context.span_id(), "{} under {}", c.name, p.name);
}

/// bp の先の System (先に [`setup_trace_target`] を呼んでおく) の [`TARGET_NAME`] を、span の中から呼び、
/// 呼ぶ側の CLIENT span・受ける側の SERVER span・Process の span が 1 本のトレースにつながることを確かめる。
/// `broker_type` は `juiz.broker.type` に出るブローカーの型名
pub fn check_trace_propagation(bp: &mut dyn BrokerProxy, broker_type: &str) -> JuizResult<()> {
    let ids = bp.process_list(false, None)?;
    let id: ProcessIdentifier = ids
        .iter()
        .find(|id| id.to_string().contains(TARGET_NAME))
        .unwrap_or_else(|| panic!("{TARGET_NAME} is not in {ids:?}"))
        .clone();
    let (value, spans) = collect_spans(|provider| {
        let tracer = provider.tracer("juiz_broker_suite");
        let cx = Context::current_with_span(tracer.start("suite.root"));
        let v = {
            let _g = cx.clone().attach();
            bp.process_call(&id, CapsuleMap::new())
        };
        cx.span().end();
        v
    })?;
    assert_eq!(value.lock_as_value(|v| v.as_i64())?, Some(7));

    let root = find(&spans, "suite.root", SpanKind::Internal);
    let trace: Vec<SpanData> = spans
        .iter()
        .filter(|s| s.span_context.trace_id() == root.span_context.trace_id())
        .cloned()
        .collect();
    let client = find(&trace, "process/call", SpanKind::Client);
    let server = find(&trace, "process/call", SpanKind::Server);
    let process = find(&trace, &format!("process.call {TARGET_NAME}"), SpanKind::Internal);
    assert_child(client, root);
    assert_child(server, client);
    assert!(server.parent_span_is_remote, "the server span's parent comes from the frame");
    assert_child(process, server);
    for s in [client, server] {
        assert_eq!(attr(s, "rpc.system.name").as_deref(), Some("juiz"));
        assert_eq!(attr(s, "rpc.method").as_deref(), Some("process/call"));
        assert_eq!(attr(s, "juiz.broker.type").as_deref(), Some(broker_type));
        assert_eq!(attr(s, "juiz.broker.method").as_deref(), Some("update"));
        assert!(attr(s, "juiz.target.id").is_some_and(|t| t.contains(TARGET_NAME)), "{:?}", s.attributes);
    }
    assert_eq!(
        trace.len(),
        4,
        "{:?}",
        trace.iter().map(|s| s.name.to_string()).collect::<Vec<_>>()
    );
    Ok(())
}
