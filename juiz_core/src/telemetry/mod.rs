//! OpenTelemetry の薄い口 (docs/spec/telemetry.md §3.2)
//!
//! 差し込む側 (Process など) は `#[cfg(feature = "otel")]` を書かず、ここの関数と型だけを使う。
//! feature `otel` が無いビルドでは、関数は何もせず、型は大きさ 0 になる。
//! feature があっても conf で有効にしていなければ、span を作る関数は時刻も読まずに戻る。
//!
//! Step 1 (#711) は土台 (conf・初期化・終了) と Process の span (§6.2)。

mod options;
#[cfg(feature = "otel")]
mod otel;
#[cfg(not(feature = "otel"))]
mod noop;
#[cfg(test)]
mod tests;

pub use options::{
    check_endpoint, resolve, set_enable_option, set_endpoint_option, telemetry_conf, EcSpans,
    Protocol, TelemetryConf, TelemetrySettings,
};

#[cfg(feature = "otel")]
use otel as imp;
#[cfg(not(feature = "otel"))]
use noop as imp;

#[cfg(feature = "otel")]
pub use otel::{install_tracer_provider, uninstall_tracer_provider, SCHEMA_URL};
/// テストやベンチマークで provider を作るため、使っている版の API と SDK を出しておく
#[cfg(feature = "otel")]
pub use {opentelemetry, opentelemetry_sdk};

pub use imp::{EcScope, ProcessSpan, ProcessSpanInfo};

use crate::prelude::*;

/// このビルドに feature `otel` が入っているか
pub const BUILT_WITH_OTEL: bool = cfg!(feature = "otel");

/// Process の入口 (§6.2 の `juiz.process.operation`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessOperation {
    Call,
    CallPartial,
    Invoke,
    Execute,
    PushBy,
}

impl ProcessOperation {
    pub const ALL: [ProcessOperation; 5] = [
        ProcessOperation::Call,
        ProcessOperation::CallPartial,
        ProcessOperation::Invoke,
        ProcessOperation::Execute,
        ProcessOperation::PushBy,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            ProcessOperation::Call => "call",
            ProcessOperation::CallPartial => "call_partial",
            ProcessOperation::Invoke => "invoke",
            ProcessOperation::Execute => "execute",
            ProcessOperation::PushBy => "push_by",
        }
    }

    #[allow(dead_code)]
    fn index(&self) -> usize {
        *self as usize
    }
}

/// Process の span に足す印 (§6.2 の `memo_hit` / `skipped` / `output_none`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessMark {
    MemoHit,
    Skipped,
    OutputNone,
}

impl ProcessMark {
    #[allow(dead_code)]
    fn key(&self) -> &'static str {
        match self {
            ProcessMark::MemoHit => "juiz.process.memo_hit",
            ProcessMark::Skipped => "juiz.process.skipped",
            ProcessMark::OutputNone => "juiz.process.output_none",
        }
    }
}

/// System の起動の初めに呼ぶ (§4.6)。
///
/// conf の `option.telemetry` を読んで決め、有効なら provider を作って大域に置く。
/// 値の誤りはエラー (§4.5)。feature が無い・exporter が作れないときは警告を出して無効のまま続ける (§4.4・§10.3)。
/// 決めた値を返す (`option.telemetry` が無ければ None)。`system/profile` に載せるため
pub fn init(manifest: &Value, uuid: &str) -> JuizResult<Option<TelemetrySettings>> {
    let conf = telemetry_conf(manifest)?;
    let settings = resolve(&conf, |k| std::env::var(k).ok());
    if settings.enable {
        imp::start(&settings, &resource_info(manifest, uuid, &settings));
    }
    Ok(conf.present.then_some(settings))
}

/// System を止めるとき (ブローカーを止めた後) に呼ぶ。送り残しを flush して閉じる (合わせて 5 秒まで、§4.6)
pub fn shutdown() {
    imp::shutdown();
}

/// Process の span を始める (§6.2)。戻り値を落とすと span が閉じる。
///
/// 同じ Process の別の入口の中から呼ばれたときと、EC から動いているとき (Step 1〜4 は作らない、§13) は何もしない
#[inline]
pub fn process_span(info: &ProcessSpanInfo, op: ProcessOperation) -> ProcessSpan {
    imp::process_span(info, op)
}

/// EC が Process を動かす間、この値を持っておく。持っている間は、そのスレッドで Process の span を作らない
/// (docs/spec/telemetry.md §13: EC の span は Step 5 で入れるまで、EC の下は `ec_spans: off` と同じ)
#[inline]
pub fn ec_scope() -> EcScope {
    imp::ec_scope()
}

/// Resource の属性 (§5) の元
#[derive(Debug, Clone, Default)]
pub struct ResourceInfo {
    pub service_name: String,
    pub namespace: Option<String>,
    pub instance_id: String,
    pub system_name: Option<String>,
    pub package_name: Option<String>,
    pub package_version: Option<String>,
}

fn resource_info(manifest: &Value, uuid: &str, s: &TelemetrySettings) -> ResourceInfo {
    let system_name = crate::naming::name_of_manifest(manifest);
    let namespace = crate::naming::namespace_of_manifest(manifest);
    let namespace = (!namespace.is_empty()).then_some(namespace);
    // 既定は「ネームスペース付きの登録名」(§5)
    let registered = system_name
        .as_ref()
        .map(|n| crate::naming::registered_name(namespace.as_deref().unwrap_or(""), n));
    let package = manifest.get("package");
    let pkg = |k: &str| {
        package
            .and_then(|p| p.get(k))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    ResourceInfo {
        service_name: s
            .service_name
            .clone()
            .or(registered)
            .unwrap_or_else(|| "juiz".to_owned()),
        namespace,
        instance_id: uuid.to_owned(),
        system_name,
        package_name: pkg("name"),
        package_version: pkg("version"),
    }
}
