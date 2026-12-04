# OpenTelemetry Step 8 (issue #718、docs/spec/telemetry.md §6.7) のテスト用。
# Process の中で opentelemetry-python の span を作り、その文脈と親を文字列で返す。
# opentelemetry-api / opentelemetry-sdk が無ければ "missing" を返す
from juiz import juiz_process

try:
    from opentelemetry import trace
    from opentelemetry.sdk.trace import TracerProvider

    # 大域の provider は変えない (テストのほかの部分に影響させない)
    _tracer = TracerProvider().get_tracer("py_otel_context")
except ImportError:
    _tracer = None


@juiz_process
def py_otel_context(x: int = 0) -> str:
    if _tracer is None:
        return "missing"
    outer = trace.get_current_span().get_span_context()
    if not outer.is_valid:
        return "invalid"
    with _tracer.start_as_current_span("py.work") as span:
        ctx = span.get_span_context()
        parent = span.parent
        return "{:032x} {:016x} {:016x} {} {}".format(
            ctx.trace_id,
            outer.span_id,
            parent.span_id if parent is not None else 0,
            int(parent.is_remote) if parent is not None else -1,
            int(span.is_recording()),
        )
