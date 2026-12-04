//! Python の Process の中で opentelemetry-python が作る span が、juiz の Process の span の子になること
//! (docs/spec/telemetry.md §6.7・§11 の Step 8、issue #718)
//!
//! ```text
//! process.call pyotel0      (juiz、Rust の in-memory の exporter で受ける)
//!   └ py.work               (opentelemetry-python の SDK、Python の中で作る)
//! ```
//!
//! Python の span は Python の SDK の provider に出るので、Process の戻り値で文脈と親を返してもらって比べる。
//! Python に opentelemetry-api・opentelemetry-sdk が無ければ飛ばす。ただし環境変数
//! `JUIZ_TEST_OTEL_PYTHON=1` のとき (scripts/test-otel.sh) は失敗にする。
//! feature otel のときだけ動く。CI では scripts/test-otel.sh が動かす。

use juiz_core::prelude::*;
use juiz_core::telemetry::opentelemetry::trace::{
    SpanKind, TraceContextExt, Tracer as _, TracerProvider as _,
};
use juiz_core::telemetry::opentelemetry::Context;
use juiz_core::telemetry::opentelemetry_sdk::trace::{Sampler, SdkTracerProvider, SpanData};
use juiz_sdk::process_identifier::ProcessIdentifier;

use crate::brokers::http_telemetry::{kind_of, Collector, OTEL_SERIAL};

fn manifest() -> Value {
    jvalue!({
        "name": "python_telemetry_test",
        "option": {
            "http_broker": { "start": false },
            "pythonpath": ["../../../bindings/pyjuiz"]
        },
        "plugins": {
            "process_factories": {
                "py_otel_context": { "language": "python", "path": "tests/python" }
            }
        },
        "processes": [
            { "type_name": "py_otel_context", "name": "pyotel0", "use_memo": false }
        ]
    })
}

fn call(system: &System) -> JuizResult<String> {
    let id: ProcessIdentifier = "core://core/process/pyotel0::py_otel_context".try_into()?;
    let out = system
        .core_broker()
        .lock()?
        .process_call(&id, jvalue!({ "x": 1 }).try_into()?)?;
    out.lock_as_value(|v| v.as_str().unwrap_or_default().to_owned())
}

fn python_has_otel() -> bool {
    std::process::Command::new("python3")
        .args(["-c", "import opentelemetry.sdk.trace"])
        .status()
        .is_ok_and(|s| s.success())
}

/// 文脈を渡さないとき ("invalid")、渡したとき (Python の戻り値)、外の span の中から呼んだときの戻り値と、出た span
fn run(provider: Option<&SdkTracerProvider>) -> JuizResult<(String, String, String)> {
    let mut out = (String::new(), String::new(), String::new());
    System::new(manifest())?
        .setup()?
        .run_and_do_once(|system| {
            out.0 = call(system)?;
            if let Some(provider) = provider {
                juiz_core::telemetry::install_tracer_provider(provider.clone());
                let r = (|| -> JuizResult<(String, String)> {
                    let first = call(system)?;
                    let cx =
                        Context::current_with_span(provider.tracer("test").start("pyotel.root"));
                    let second = {
                        let _g = cx.clone().attach();
                        call(system)
                    };
                    cx.span().end();
                    Ok((first, second?))
                })();
                juiz_core::telemetry::uninstall_tracer_provider();
                (out.1, out.2) = r?;
            }
            Ok(())
        })?;
    Ok(out)
}

/// Python の戻り値 "<trace_id> <外の span_id> <py.work の親の span_id> <親が remote か> <記録したか>"
fn fields(s: &str) -> Vec<String> {
    s.split(' ').map(str::to_owned).collect()
}

fn check(spans: &[SpanData], s: &str) -> SpanData {
    let f = fields(s);
    assert_eq!(f.len(), 5, "unexpected answer from python: {s:?}");
    let span = spans
        .iter()
        .find(|x| x.name == "process.call pyotel0" && x.span_context.span_id().to_string() == f[1])
        .unwrap_or_else(|| {
            panic!(
                "no juiz span {} in {:?}",
                f[1],
                spans
                    .iter()
                    .map(|s| (s.name.to_string(), s.span_context.span_id()))
                    .collect::<Vec<_>>()
            )
        })
        .clone();
    // py.work は juiz の Process の span の子で、同じトレース
    assert_eq!(f[0], span.span_context.trace_id().to_string());
    assert_eq!(f[2], f[1]);
    assert_eq!(f[3], "1", "parent of py.work is remote");
    assert_eq!(f[4], "1", "py.work is recorded (parent is sampled)");
    span
}

#[test]
fn python_spans_become_children_of_the_process_span() -> JuizResult<()> {
    crate::common::logger::init();
    if !python_has_otel() {
        assert!(
            std::env::var("JUIZ_TEST_OTEL_PYTHON").is_err(),
            "opentelemetry-sdk is not installed in python3"
        );
        eprintln!("skipped: opentelemetry-sdk is not installed in python3");
        return Ok(());
    }
    let _serial = OTEL_SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let c = Collector::default();
    let provider = SdkTracerProvider::builder()
        .with_sampler(Sampler::ParentBased(Box::new(Sampler::AlwaysOn)))
        .with_simple_exporter(c.clone())
        .build();
    let (off, first, second) = run(Some(&provider))?;
    let _ = provider.shutdown();
    let spans = c.0.lock().unwrap().clone();

    // OTel を使っていないときは、Python に文脈を渡さない
    assert_eq!(off, "invalid");
    // Process の span が根のとき
    let first = check(&spans, &first);
    assert_eq!(
        first.parent_span_id,
        juiz_core::telemetry::opentelemetry::trace::SpanId::INVALID
    );
    // 外の span の中から呼んだとき、py.work は外の span と同じトレース
    let second = check(&spans, &second);
    let root = kind_of(&spans, "pyotel.root", SpanKind::Internal);
    assert_eq!(second.parent_span_id, root.span_context.span_id());
    assert_eq!(second.span_context.trace_id(), root.span_context.trace_id());
    Ok(())
}
