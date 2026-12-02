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

// ---- Step 5 (#715): 1 kHz の EC の周期への影響 (docs/spec/telemetry.md §6.5・§8) ----
//
// 組み込みの TimerEC と同じ回し方 (予定の時刻まで眠り、svc_scheduled を呼び、周期を超えたら過ぎた予定を飛ばす) で
// 1 kHz の EC を 3 秒ずつ回し、周期の平均・ばらつき・p99・最大、1 回の処理の時間、超過の回数を比べる。
//
// ```sh
// cargo test --release -p juiz_core --features otel --test integration -- bench::telemetry::bench_telemetry_ec_1khz --ignored --nocapture --test-threads=1
// ```

const EC_RATE: f64 = 1000.0;
const EC_SECONDS: u64 = 3;

struct EcStats {
    periods: Vec<f64>,
    executions: Vec<f64>,
    overruns: usize,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[i]
}

fn run_ec(core: &std::sync::Arc<std::sync::Mutex<juiz_core::ExecutionContextCore>>) -> EcStats {
    let period = Duration::from_secs_f64(1.0 / EC_RATE);
    let end = Instant::now() + Duration::from_secs(EC_SECONDS);
    let mut wakeup = Instant::now();
    let mut last: Option<Instant> = None;
    let mut stats = EcStats {
        periods: Vec::new(),
        executions: Vec::new(),
        overruns: 0,
    };
    // holder の周期のスレッドと同じく EC の印を持つ
    let _ec = juiz_core::telemetry::ec_scope();
    while Instant::now() < end {
        let now = Instant::now();
        if wakeup > now {
            std::thread::sleep(wakeup - now);
        }
        let start = Instant::now();
        core.lock().unwrap().svc_scheduled(wakeup, period).unwrap();
        let finish = Instant::now();
        if let Some(l) = last {
            stats.periods.push(start.duration_since(l).as_secs_f64());
        }
        last = Some(start);
        stats.executions.push(finish.duration_since(start).as_secs_f64());
        if finish > wakeup + period {
            stats.overruns += 1;
        }
        // TimerEC の next_wakeup と同じ
        let next = wakeup + period;
        wakeup = if next > finish {
            next
        } else {
            let behind = finish.duration_since(next);
            next + period * ((behind.as_nanos() / period.as_nanos()) as u32 + 1)
        };
    }
    stats
}

fn print_ec(label: &str, s: EcStats) {
    let mut p = s.periods;
    p.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = p.iter().sum::<f64>() / p.len() as f64;
    let sd = (p.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / p.len() as f64).sqrt();
    let mut e = s.executions;
    e.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let emean = e.iter().sum::<f64>() / e.len() as f64;
    let us = |x: f64| format!("{:.1}", x * 1e6);
    println!(
        "| {label} | {} | {} | {} | {} | {} | {} | {} | {} |",
        p.len() + 1,
        us(mean),
        us(sd),
        us(percentile(&p, 0.99)),
        us(*p.last().unwrap()),
        us(emean),
        us(percentile(&e, 0.99)),
        s.overruns
    );
}

#[test]
#[ignore = "bench: release で手動実行する"]
fn bench_telemetry_ec_1khz() {
    // 何もしない Process を 1 つ動かす EC
    let m = ProcessManifest::new("bench_inc")
        .name("benchec0")
        .add_int_arg("v", "input", 0);
    let p = ProcessPtr::new(process_new(m, inc).unwrap());
    let core = juiz_core::ExecutionContextCore::new();
    {
        let mut c = core.lock().unwrap();
        c.set_cycle_observer(juiz_core::telemetry::ec_cycle_observer(
            "core://core/ExecutionContext/benchec::TimerEC",
            "TimerEC",
            "benchec",
        ));
        c.bind(p.clone()).unwrap();
    }

    println!();
    println!("| 場合 | 周期の数 | 周期の平均 (µs) | 標準偏差 (µs) | p99 (µs) | 最大 (µs) | 処理の平均 (µs) | 処理の p99 (µs) | 超過 |");
    println!("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    print_ec(
        if juiz_core::telemetry::BUILT_WITH_OTEL {
            "off (feature otel あり、provider なし)"
        } else {
            "off (feature otel なし)"
        },
        run_ec(&core),
    );

    #[cfg(feature = "otel")]
    {
        use juiz_core::telemetry::opentelemetry_sdk::error::OTelSdkResult;
        use juiz_core::telemetry::opentelemetry_sdk::metrics::data::ResourceMetrics;
        use juiz_core::telemetry::opentelemetry_sdk::metrics::exporter::PushMetricExporter;
        use juiz_core::telemetry::opentelemetry_sdk::metrics::{
            PeriodicReader, SdkMeterProvider, Temporality,
        };
        use juiz_core::telemetry::opentelemetry_sdk::trace::{
            BatchSpanProcessor, Sampler, SdkTracerProvider, SpanData, SpanExporter,
        };
        use juiz_core::telemetry::{EcSpanProcessor, EcSpans, JuizSampler};

        #[derive(Debug)]
        struct Discard;
        impl SpanExporter for Discard {
            async fn export(&self, _batch: Vec<SpanData>) -> OTelSdkResult {
                Ok(())
            }
        }
        impl PushMetricExporter for Discard {
            async fn export(&self, _metrics: &ResourceMetrics) -> OTelSdkResult {
                Ok(())
            }
            fn force_flush(&self) -> OTelSdkResult {
                Ok(())
            }
            fn shutdown_with_timeout(&self, _timeout: Duration) -> OTelSdkResult {
                Ok(())
            }
            fn temporality(&self) -> Temporality {
                Temporality::Cumulative
            }
        }

        // メトリクスは 1 秒ごとに送る (既定の 60 秒より厳しく)
        let meter = SdkMeterProvider::builder()
            .with_reader(
                PeriodicReader::builder(Discard)
                    .with_interval(Duration::from_secs(1))
                    .build(),
            )
            .build();
        juiz_core::telemetry::install_meter_provider(meter.clone());
        print_ec("metrics", run_ec(&core));

        for (label, mode) in [
            ("metrics + ec_spans: off", EcSpans::Off),
            ("metrics + ec_spans: overrun (既定)", EcSpans::Overrun),
            ("metrics + ec_spans: all (sample_ratio 1)", EcSpans::All),
        ] {
            let provider = SdkTracerProvider::builder()
                .with_sampler(JuizSampler::new(Sampler::ParentBased(Box::new(
                    Sampler::TraceIdRatioBased(1.0),
                ))))
                .with_span_processor(EcSpanProcessor::new(
                    BatchSpanProcessor::builder(Discard).build(),
                ))
                .build();
            juiz_core::telemetry::set_ec_spans(mode);
            juiz_core::telemetry::install_tracer_provider(provider.clone());
            print_ec(label, run_ec(&core));
            juiz_core::telemetry::uninstall_tracer_provider();
            let _ = provider.shutdown();
        }
        juiz_core::telemetry::set_ec_spans(EcSpans::Overrun);
        juiz_core::telemetry::uninstall_meter_provider();
        let _ = meter.shutdown();
    }
}
