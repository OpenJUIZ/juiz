//! 2 つの System を HTTP でつなぎ、呼んだ側と呼ばれた側が 1 本のトレースになることの統合テスト
//! (docs/spec/telemetry.md §6.6・§7.2・§11 の Step 3、issue #713)
//!
//! System B の Process の中から、HTTP のプロキシで System A の Process を呼ぶ。
//!
//! ```text
//! process.call o13caller (B)
//!   └ process/call CLIENT (B、traceparent を書く)
//!       └ process/call SERVER (A、traceparent を読む)
//!           └ process.call o13remote (A)
//! ```
//!
//! feature otel のときだけ動く。CI では scripts/test-otel.sh が動かす。

use std::sync::{Arc, Mutex, OnceLock, RwLock};

use juiz_core::prelude::*;
use juiz_core::testing::SystemTestExt;
use juiz_core::telemetry::opentelemetry::trace::{SpanId, SpanKind, TraceId};
use juiz_core::telemetry::opentelemetry_sdk::error::OTelSdkResult;
use juiz_core::telemetry::opentelemetry_sdk::trace::{
    Sampler, SdkTracerProvider, SpanData, SpanExporter,
};
use juiz_sdk::process_identifier::ProcessIdentifier;

use crate::brokers::broker_api::find_process;


/// provider は大域なので、OTel の統合テスト (http_telemetry・ipc_telemetry) は 1 つずつ動かす
pub(crate) static OTEL_SERIAL: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Default)]
pub(crate) struct Collector(pub(crate) Arc<Mutex<Vec<SpanData>>>);

impl SpanExporter for Collector {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        self.0.lock().unwrap().extend(batch);
        Ok(())
    }
}

/// B の Process が A の Process を呼ぶためのプロキシと ID
static REMOTE: OnceLock<(Arc<RwLock<dyn BrokerProxy>>, ProcessIdentifier)> = OnceLock::new();

fn remote_body(_args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!(1).into())
}

fn caller_body(_args: CapsuleMap) -> JuizResult<Capsule> {
    let (proxy, id) = REMOTE.get().expect("remote is set");
    let v = juiz_borrow(proxy)?.process_call(id, CapsuleMap::new())?;
    let n = v.lock_as_value(|v| v.as_i64().unwrap_or(0))?;
    Ok(jvalue!(n + 1).into())
}

pub(crate) fn register(
    system: &System,
    type_name: &str,
    name: &str,
    f: fn(CapsuleMap) -> JuizResult<Capsule>,
) -> JuizResult<ProcessPtr> {
    let mut cb = system.core_broker().lock_mut()?;
    let worker = cb.worker_mut();
    let pf = process_factory_create(ProcessManifest::new(type_name).use_memo(false), f)?;
    worker
        .store_mut()
        .processes
        .register_factory(type_name, pf)?;
    worker.create_process_ref(&ProcessManifest::new(type_name).name(name).use_memo(false))
}

fn manifest(name: &str, port: i64) -> Value {
    jvalue!({
        "name": name,
        "option": { "http_broker": { "start": true, "port": port } }
    })
}

pub(crate) fn kind_of<'a>(spans: &'a [SpanData], name: &str, kind: SpanKind) -> &'a SpanData {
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

pub(crate) fn is_child(c: &SpanData, p: &SpanData) {
    assert_eq!(
        c.span_context.trace_id(),
        p.span_context.trace_id(),
        "{} in the trace of {}",
        c.name,
        p.name
    );
    assert_eq!(
        c.parent_span_id,
        p.span_context.span_id(),
        "{} under {}",
        c.name,
        p.name
    );
}

pub(crate) fn attr<'a>(s: &'a SpanData, key: &str) -> Option<String> {
    s.attributes
        .iter()
        .find(|kv| kv.key.as_str() == key)
        .map(|kv| kv.value.as_str().into_owned())
}

#[test]
fn two_systems_over_http_make_one_trace() -> JuizResult<()> {
    crate::common::logger::init();
    let _serial = OTEL_SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let c = Collector::default();
    let provider = SdkTracerProvider::builder()
        .with_sampler(Sampler::ParentBased(Box::new(Sampler::AlwaysOn)))
        .with_simple_exporter(c.clone())
        .build();
    juiz_core::telemetry::install_tracer_provider(provider.clone());

    let mut port_a = 0;
    let result = System::new(manifest("otel_http_a", 0))?
        .setup()?
        .run_and_do_once(|a| {
            port_a = a.http_port()?;
            let port_a = port_a;
            register(a, "otel_http_remote", "o13remote", remote_body)?;
            System::new(manifest("otel_http_b", 0))?
                .setup()?
                .run_and_do_once(|b| {
                    let proxy = b.core_broker().lock()?.worker().broker_proxy(
                        "http",
                        format!("localhost:{port_a}").as_str(),
                        true,
                    )?;
                    let ids = juiz_borrow(&proxy)?.process_list(false, None)?;
                    let id = find_process(&ids, "o13remote").clone();
                    let _ = REMOTE.set((proxy, id.clone()));
                    let caller = register(b, "otel_http_caller", "o13caller", caller_body)?;

                    c.0.lock().unwrap().clear();
                    let v = caller.lock()?.call(CapsuleMap::new())?;
                    assert_eq!(v.lock_as_value(|v| v.as_i64())?, Some(2));

                    // juiz の外から traceparent を付けて呼ぶと、その子になる
                    let client = reqwest::blocking::Client::new();
                    let id_str: String = id.clone().into();
                    let res = client
                        .patch(format!("http://127.0.0.1:{port_a}/api/process/call"))
                        .query(&[("identifier", id_str.as_str())])
                        .header(
                            "traceparent",
                            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
                        )
                        .json(&jvalue!({}))
                        .send()?;
                    assert!(res.status().is_success(), "{:?}", res.text());
                    Ok(())
                })
        });
    juiz_core::telemetry::uninstall_tracer_provider();
    let _ = provider.shutdown();
    result?;

    let spans = c.0.lock().unwrap().clone();
    let caller = kind_of(&spans, "process.call o13caller", SpanKind::Internal);
    let trace: Vec<SpanData> = spans
        .iter()
        .filter(|s| s.span_context.trace_id() == caller.span_context.trace_id())
        .cloned()
        .collect();
    let client = kind_of(&trace, "process/call", SpanKind::Client);
    let server = kind_of(&trace, "process/call", SpanKind::Server);
    let remote = kind_of(&trace, "process.call o13remote", SpanKind::Internal);
    is_child(client, caller);
    is_child(server, client);
    assert!(server.parent_span_is_remote);
    is_child(remote, server);
    assert_eq!(caller.parent_span_id, SpanId::INVALID);
    assert_eq!(attr(client, "server.address").as_deref(), Some("localhost"));
    assert_eq!(
        attr(client, "server.port").as_deref(),
        Some(port_a.to_string().as_str())
    );
    for s in [client, server] {
        assert_eq!(attr(s, "rpc.system.name").as_deref(), Some("juiz"));
        assert_eq!(attr(s, "rpc.method").as_deref(), Some("process/call"));
        assert_eq!(attr(s, "juiz.broker.type").as_deref(), Some("http"));
        assert_eq!(attr(s, "juiz.broker.method").as_deref(), Some("update"));
        assert!(attr(s, "juiz.target.id").is_some_and(|t| t.contains("o13remote")));
    }
    // System A と B の span (Resource は同じプロセスなので同じ) が 1 本のトレースに 4 つ
    assert_eq!(
        trace.len(),
        4,
        "{:?}",
        trace.iter().map(|s| s.name.to_string()).collect::<Vec<_>>()
    );

    // 外から付けた traceparent
    let given = TraceId::from_hex("4bf92f3577b34da6a3ce929d0e0e4736").unwrap();
    let outer: Vec<&SpanData> = spans
        .iter()
        .filter(|s| s.span_context.trace_id() == given)
        .collect();
    let server = outer
        .iter()
        .find(|s| s.span_kind == SpanKind::Server)
        .expect("server span under the given traceparent");
    assert_eq!(
        server.parent_span_id,
        SpanId::from_hex("00f067aa0ba902b7").unwrap()
    );
    assert!(outer
        .iter()
        .any(|s| s.name == "process.call o13remote"
            && s.parent_span_id == server.span_context.span_id()));
    Ok(())
}
