//! Python の Process の中で opentelemetry-python が作る span を、juiz の Process の span の子にする
//! (docs/spec/telemetry.md §6.7、issue #718)
//!
//! Python の関数を呼ぶ間だけ、juiz の今の文脈 (`traceparent`・`tracestate`) を opentelemetry-python の
//! 文脈 (contextvars) に attach する。opentelemetry-api が入っていなければ何もしない (最初の 1 回だけ調べる)。
//! OTel を有効にしていない・feature `otel` が無いときは、Python のモジュールを探しにも行かない。

use std::sync::atomic::{AtomicBool, Ordering};

use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::PyDict;

use crate::telemetry::TraceContext;
use juiz_sdk::log;

/// opentelemetry-python の関数 (読み込んだら使い回す)
struct PyOtel {
    /// `TraceContextTextMapPropagator().extract` (W3C Trace Context で読む。利用者が大域の propagator を変えていても使わない)
    extract: Py<PyAny>,
    /// `opentelemetry.context.attach`
    attach: Py<PyAny>,
    /// `opentelemetry.context.detach`
    detach: Py<PyAny>,
}

/// None は opentelemetry-api が入っていないとき
static PY_OTEL: PyOnceLock<Option<PyOtel>> = PyOnceLock::new();

/// Python に文脈を渡したことがあるか (終わるときに flush するかどうか)
static LINKED: AtomicBool = AtomicBool::new(false);

fn load(py: Python<'_>) -> PyResult<PyOtel> {
    let context = py.import("opentelemetry.context")?;
    let propagator = py
        .import("opentelemetry.trace.propagation.tracecontext")?
        .getattr("TraceContextTextMapPropagator")?
        .call0()?;
    Ok(PyOtel {
        extract: propagator.getattr("extract")?.unbind(),
        attach: context.getattr("attach")?.unbind(),
        detach: context.getattr("detach")?.unbind(),
    })
}

fn py_otel(py: Python<'_>) -> Option<&PyOtel> {
    PY_OTEL
        .get_or_init(py, || match load(py) {
            Ok(v) => Some(v),
            Err(e) => {
                log::info!(
                    "opentelemetry-api が Python に見つからないので、Python の Process の中の span は juiz の span につながりません ({e})"
                );
                None
            }
        })
        .as_ref()
}

/// juiz の今の文脈を opentelemetry-python に attach して `f` を呼ぶ
pub(super) fn with_trace_context<T>(py: Python<'_>, f: impl FnOnce() -> T) -> T {
    let mut carrier: Vec<(String, String)> = Vec::new();
    TraceContext::current().inject(|name, value| carrier.push((name.to_owned(), value)));
    if carrier.is_empty() {
        return f();
    }
    let Some(otel) = py_otel(py) else {
        return f();
    };
    let token = match attach(py, otel, &carrier) {
        Ok(token) => token,
        Err(e) => {
            log::debug!("could not attach the trace context to opentelemetry-python ({e})");
            return f();
        }
    };
    LINKED.store(true, Ordering::Relaxed);
    let r = f();
    if let Err(e) = otel.detach.call1(py, (token,)) {
        log::debug!("could not detach the trace context from opentelemetry-python ({e})");
    }
    r
}

fn attach(py: Python<'_>, otel: &PyOtel, carrier: &[(String, String)]) -> PyResult<Py<PyAny>> {
    let dict = PyDict::new(py);
    for (k, v) in carrier {
        dict.set_item(k, v)?;
    }
    let cx = otel.extract.call1(py, (dict,))?;
    otel.attach.call1(py, (cx,))
}

/// opentelemetry-python の TracerProvider に送り残しの span を送らせる (§4.6)。
/// 埋め込みの Python (feature `embed-python`、juiz_app) は終わるときに atexit が動かないので、
/// juiz の System を止めるときに呼ぶ。pip の juiz (extension-module) は Python が終わるときに
/// opentelemetry-python が自分で flush するので何もしない (止める途中で GIL を待たないように)。
/// Python に文脈を渡したことが無ければ何もしない
pub fn flush() {
    if !cfg!(feature = "embed-python") || !LINKED.load(Ordering::Relaxed) {
        return;
    }
    let r = Python::attach(|py| -> PyResult<()> {
        let provider = py
            .import("opentelemetry.trace")?
            .getattr("get_tracer_provider")?
            .call0()?;
        if provider.hasattr("force_flush")? {
            let kwargs = PyDict::new(py);
            kwargs.set_item("timeout_millis", 5000)?;
            provider.getattr("force_flush")?.call((), Some(&kwargs))?;
        }
        Ok(())
    });
    if let Err(e) = r {
        log::debug!("could not flush the spans of opentelemetry-python ({e})");
    }
}
