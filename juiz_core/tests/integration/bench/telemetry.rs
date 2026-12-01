//! OpenTelemetry の span を作ることで Process の call 1 回あたりがどれだけ増えるかのベンチマーク
//! (docs/spec/telemetry.md §3.3・§10.1、issue #711)
//!
//! 何もしない Rust の Process (引数 1 つに 1 を足す) を `call` し、次の場合の 1 回あたりの時間を測る。
//!
//! - off: OTel を有効にしていない (feature otel が無いビルドと、あっても provider を置いていないとき)
//! - unsampled: provider を置き、`sample_ratio: 0` (span を作るがサンプルしない)
//! - sampled: provider を置き、すべてサンプルして BatchSpanProcessor で送る (送り先は捨てるだけの exporter)
//!
//! unsampled・sampled は feature otel のときだけ測る。次のように release で実行する。
//!
//! ```sh
//! cargo test --release -p juiz_core --test integration -- bench::telemetry --ignored --nocapture --test-threads=1
//! cargo test --release -p juiz_core --features otel --test integration -- bench::telemetry --ignored --nocapture --test-threads=1
//! ```
use std::time::{Duration, Instant};

use juiz_core::prelude::*;

const N: u32 = 200_000;
const ROUNDS: u32 = 5;

fn inc(args: CapsuleMap) -> JuizResult<Capsule> {
    let v = args.get("v")?.lock_as_value(|v| v.as_i64().unwrap_or(0))?;
    Ok(jvalue!(v + 1).into())
}

/// `N` 回呼んだときの 1 回あたりの時間。`ROUNDS` 回測って一番短いもの
fn time_per_call(p: &ProcessPtr) -> Duration {
    let call = || {
        let mut args = CapsuleMap::new();
        args.insert("v".to_owned(), jvalue!(1).into());
        p.lock().unwrap().call(args).unwrap();
    };
    for _ in 0..1000 {
        call();
    }
    let mut best = Duration::MAX;
    for _ in 0..ROUNDS {
        let start = Instant::now();
        for _ in 0..N {
            call();
        }
        best = best.min(start.elapsed() / N);
    }
    best
}

fn ns(d: Duration) -> String {
    format!("{:.0}", d.as_secs_f64() * 1e9)
}

#[test]
#[ignore = "bench: release で手動実行する"]
fn bench_telemetry_process_call() {
    let m = ProcessManifest::new("bench_inc")
        .name("benchinc0")
        .add_int_arg("v", "input", 0);
    let p = ProcessPtr::new(process_new(m, inc).unwrap());

    println!();
    println!("| 場合 | call 1 回 (ns) |");
    println!("| --- | ---: |");
    let off = time_per_call(&p);
    println!(
        "| off (feature otel {}) | {} |",
        if juiz_core::telemetry::BUILT_WITH_OTEL {
            "あり、provider なし"
        } else {
            "なし"
        },
        ns(off)
    );

    #[cfg(feature = "otel")]
    {
        use juiz_core::telemetry::opentelemetry_sdk::error::OTelSdkResult;
        use juiz_core::telemetry::opentelemetry_sdk::trace::{
            Sampler, SdkTracerProvider, SpanData, SpanExporter,
        };

        #[derive(Debug)]
        struct Discard;
        impl SpanExporter for Discard {
            async fn export(&self, _batch: Vec<SpanData>) -> OTelSdkResult {
                Ok(())
            }
        }

        for (label, ratio) in [
            ("unsampled (sample_ratio 0)", 0.0),
            ("sampled (sample_ratio 1、Batch)", 1.0),
        ] {
            let provider = SdkTracerProvider::builder()
                .with_sampler(Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(
                    ratio,
                ))))
                .with_batch_exporter(Discard)
                .build();
            juiz_core::telemetry::install_tracer_provider(provider.clone());
            let t = time_per_call(&p);
            juiz_core::telemetry::uninstall_tracer_provider();
            let _ = provider.shutdown();
            println!("| {label} | {} (+{}) |", ns(t), ns(t.saturating_sub(off)));
        }
    }
}
