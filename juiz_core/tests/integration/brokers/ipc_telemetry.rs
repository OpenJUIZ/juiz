//! IPC ブローカー (JZF1 フレーム) と local ブローカーでトレースの文脈が続くことの統合テスト
//! (docs/spec/telemetry.md §7.3・§7.6・§11 の Step 4、issue #714)
//!
//! - IPC: System の Process の中から、IPC のプロキシで同じ System の Process を呼ぶ。受ける側は IPC の
//!   スレッドで動くので、文脈はフレームの `trace` だけで届く。
//!
//!   ```text
//!   process.call o14caller
//!     └ process/call CLIENT (ipc、フレームの trace に書く)
//!         └ process/call SERVER (ipc、フレームの trace を読む)
//!             └ process.call o14remote
//!   ```
//!
//! - local: 同じプロセスの中のブローカーなので CLIENT・SERVER の span は作らず、チャンネルで文脈だけを渡す。
//!   呼んだ先の Process の span は呼ぶ側の span の子になる。
//!
//! C ABI のブローカーは juiz_broker_suite::telemetry (tcp_test_broker・qmp・Zenoh で走らせる) で確かめる。
//! feature otel のときだけ動く。CI では scripts/test-otel.sh が動かす。

use std::sync::{Arc, OnceLock, RwLock};

use juiz_core::prelude::*;
use juiz_core::telemetry::opentelemetry::trace::{
    SpanId, SpanKind, TraceContextExt, Tracer as _, TracerProvider as _,
};
use juiz_core::telemetry::opentelemetry::Context;
use juiz_core::telemetry::opentelemetry_sdk::trace::{Sampler, SdkTracerProvider, SpanData};
use juiz_sdk::process_identifier::ProcessIdentifier;

use super::http_telemetry::{attr, is_child, kind_of, register, Collector, OTEL_SERIAL};
use crate::brokers::broker_api::find_process;

const IPC_NAME: &str = "otel_ipc_test";

/// caller の中から呼ぶプロキシと ID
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

/// provider を置いて f を動かし、出た span をすべて返す
fn collect(f: impl FnOnce(&SdkTracerProvider) -> JuizResult<()>) -> JuizResult<Vec<SpanData>> {
    let _serial = OTEL_SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let c = Collector::default();
    let provider = SdkTracerProvider::builder()
        .with_sampler(Sampler::ParentBased(Box::new(Sampler::AlwaysOn)))
        .with_simple_exporter(c.clone())
        .build();
    juiz_core::telemetry::install_tracer_provider(provider.clone());
    let r = f(&provider);
    juiz_core::telemetry::uninstall_tracer_provider();
    let _ = provider.shutdown();
    r?;
    let spans = c.0.lock().unwrap().clone();
    Ok(spans)
}

fn in_trace_of(spans: &[SpanData], s: &SpanData) -> Vec<SpanData> {
    spans
        .iter()
        .filter(|x| x.span_context.trace_id() == s.span_context.trace_id())
        .cloned()
        .collect()
}

fn names(spans: &[SpanData]) -> Vec<String> {
    spans.iter().map(|s| s.name.to_string()).collect()
}

/// IPC と local は同じ System で順に確かめる (provider は大域なので、テストを分けると混ざる)
#[test]
fn ipc_and_local_brokers_keep_one_trace() -> JuizResult<()> {
    crate::common::logger::init();
    let mut target_id = None;
    let spans = collect(|provider| {
        System::new(jvalue!({
            "name": "otel_ipc",
            "option": { "http_broker": { "start": false } },
            "brokers": [ { "type_name": "ipc", "name": IPC_NAME } ]
        }))?
        .setup()?
        .run_and_do_once(|system| {
            register(system, "otel_ipc_remote", "o14remote", remote_body)?;
            let worker_proxy = |type_name: &str, name: &str| {
                system
                    .core_broker()
                    .lock()?
                    .worker()
                    .broker_proxy(type_name, name, true)
            };
            let ipc = worker_proxy("ipc", IPC_NAME)?;
            let ids = juiz_borrow(&ipc)?.process_list(false, None)?;
            let id = find_process(&ids, "o14remote").clone();
            target_id = Some(id.clone());
            let _ = REMOTE.set((ipc, id.clone()));
            let caller = register(system, "otel_ipc_caller", "o14caller", caller_body)?;

            // IPC: Process の中からプロキシで呼ぶ
            let v = caller.lock()?.call(CapsuleMap::new())?;
            assert_eq!(v.lock_as_value(|v| v.as_i64())?, Some(2));

            // local: span の中からプロキシで呼ぶ (ID は local で引いたもの。IPC の ID だと IPC を通る)
            let local = worker_proxy("local", "local")?;
            let local_ids = juiz_borrow(&local)?.process_list(false, None)?;
            let local_id = find_process(&local_ids, "o14remote").clone();
            let cx = Context::current_with_span(provider.tracer("test").start("o14local.root"));
            let r = {
                let _g = cx.clone().attach();
                juiz_borrow(&local)?.process_call(&local_id, CapsuleMap::new())
            };
            cx.span().end();
            assert_eq!(r?.lock_as_value(|v| v.as_i64())?, Some(1));
            Ok(())
        })
    })?;
    assert!(target_id.is_some());

    // IPC
    let caller = kind_of(&spans, "process.call o14caller", SpanKind::Internal);
    let trace = in_trace_of(&spans, caller);
    let client = kind_of(&trace, "process/call", SpanKind::Client);
    let server = kind_of(&trace, "process/call", SpanKind::Server);
    let remote = kind_of(&trace, "process.call o14remote", SpanKind::Internal);
    assert_eq!(caller.parent_span_id, SpanId::INVALID);
    is_child(client, caller);
    is_child(server, client);
    assert!(server.parent_span_is_remote);
    is_child(remote, server);
    for s in [client, server] {
        assert_eq!(attr(s, "rpc.system.name").as_deref(), Some("juiz"));
        assert_eq!(attr(s, "rpc.method").as_deref(), Some("process/call"));
        assert_eq!(attr(s, "juiz.broker.type").as_deref(), Some("ipc"));
        assert_eq!(attr(s, "juiz.broker.method").as_deref(), Some("update"));
        assert!(attr(s, "juiz.target.id").is_some_and(|t| t.contains("o14remote")));
    }
    // IPC には住所とポートが無い
    assert_eq!(attr(client, "server.address"), None);
    assert_eq!(trace.len(), 4, "{:?}", names(&trace));

    // local: CLIENT・SERVER の span は無く、Process の span が呼ぶ側の span の子
    let root = kind_of(&spans, "o14local.root", SpanKind::Internal);
    let trace = in_trace_of(&spans, root);
    let remote = kind_of(&trace, "process.call o14remote", SpanKind::Internal);
    is_child(remote, root);
    assert_eq!(trace.len(), 2, "{:?}", names(&trace));
    Ok(())
}
