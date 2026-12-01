//! conf の `option.telemetry` と環境変数から、OTel の設定を決める (docs/spec/telemetry.md §4)
//!
//! feature `otel` の有無によらず同じに読む。`enable: false` でも値の検査 (§4.5) はする。

use crate::prelude::*;
use juiz_sdk::anyhow;

/// OTLP の送り方 (§4.1 `protocol`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Grpc,
    HttpProtobuf,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Protocol::Grpc => "grpc",
            Protocol::HttpProtobuf => "http/protobuf",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "grpc" => Some(Protocol::Grpc),
            "http/protobuf" => Some(Protocol::HttpProtobuf),
            _ => None,
        }
    }
}

/// EC の周期の span (§4.1 `ec_spans`、§6.5)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcSpans {
    Off,
    Overrun,
    All,
}

impl EcSpans {
    pub fn as_str(&self) -> &'static str {
        match self {
            EcSpans::Off => "off",
            EcSpans::Overrun => "overrun",
            EcSpans::All => "all",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(EcSpans::Off),
            "overrun" => Some(EcSpans::Overrun),
            "all" => Some(EcSpans::All),
            _ => None,
        }
    }
}

/// conf の `option.telemetry` に書いてあったもの (書いていないキーは None)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TelemetryConf {
    /// `option.telemetry` があったか (`--otel` で足したときも含む)
    pub present: bool,
    pub enable: Option<bool>,
    pub protocol: Option<Protocol>,
    pub endpoint: Option<String>,
    pub service_name: Option<String>,
    pub traces: Option<bool>,
    pub metrics: Option<bool>,
    pub logs: Option<bool>,
    pub sample_ratio: Option<f64>,
    pub ec_spans: Option<EcSpans>,
}

/// conf・環境変数・既定値から決めた設定 (§4.3 の優先順位で決めたもの)
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetrySettings {
    pub enable: bool,
    pub protocol: Protocol,
    /// conf か引数で決めた送り先。None なら opentelemetry-otlp が `OTEL_EXPORTER_OTLP_*` と既定値で決める
    pub endpoint: Option<String>,
    /// conf か `OTEL_SERVICE_NAME` で決めた名前。None なら System の名前 (§5)
    pub service_name: Option<String>,
    pub traces: bool,
    pub metrics: bool,
    pub logs: bool,
    pub sample_ratio: f64,
    pub ec_spans: EcSpans,
}

impl Default for TelemetrySettings {
    fn default() -> Self {
        TelemetrySettings {
            enable: false,
            protocol: Protocol::Grpc,
            endpoint: None,
            service_name: None,
            traces: true,
            metrics: true,
            logs: false,
            sample_ratio: 1.0,
            ec_spans: EcSpans::Overrun,
        }
    }
}

impl TelemetrySettings {
    /// 送り先がどこにも書かれていないときの既定 (§4.3)。表示用
    pub fn default_endpoint(&self) -> &'static str {
        match self.protocol {
            Protocol::Grpc => "http://localhost:4317",
            Protocol::HttpProtobuf => "http://localhost:4318",
        }
    }

    /// `system/profile` の `option.telemetry` に出す値 (§4.1)。endpoint は決めたものだけを出す
    /// (環境変数に任せたときは出さない。認証のヘッダは conf に書かせないので、ここには載らない)
    pub fn to_profile(&self) -> Value {
        let mut v = jvalue!({
            "enable": self.enable,
            "protocol": self.protocol.as_str(),
            "traces": self.traces,
            "metrics": self.metrics,
            "logs": self.logs,
            "sample_ratio": self.sample_ratio,
            "ec_spans": self.ec_spans.as_str(),
        });
        if let Some(e) = &self.endpoint {
            v["endpoint"] = jvalue!(e);
        }
        if let Some(n) = &self.service_name {
            v["service_name"] = jvalue!(n);
        }
        v
    }
}

const KNOWN_KEYS: [&str; 9] = [
    "enable",
    "protocol",
    "endpoint",
    "service_name",
    "traces",
    "metrics",
    "logs",
    "sample_ratio",
    "ec_spans",
];

fn invalid(key: &str, expected: &str, v: &Value) -> anyhow::Error {
    anyhow::Error::from(JuizError::ArgumentError {
        message: format!("option.telemetry.{key} must be {expected}, but {v}."),
    })
}

fn get_bool(key: &str, v: &Value) -> JuizResult<bool> {
    v.as_bool().ok_or_else(|| invalid(key, "true or false", v))
}

/// conf (System の manifest) の `option.telemetry` を読む (§4.1)。
///
/// 知らないキーは警告をログに出して無視する。値の誤りはエラー (§4.5)
pub fn telemetry_conf(manifest: &Value) -> JuizResult<TelemetryConf> {
    let mut c = TelemetryConf::default();
    let Some(t) = manifest.get("option").and_then(|v| v.get("telemetry")) else {
        return Ok(c);
    };
    c.present = true;
    let Some(map) = t.as_object() else {
        return Err(anyhow::Error::from(JuizError::ArgumentError {
            message: format!("option.telemetry must be a map, but {t}."),
        }));
    };
    for (k, v) in map.iter() {
        match k.as_str() {
            "enable" => c.enable = Some(get_bool(k, v)?),
            "traces" => c.traces = Some(get_bool(k, v)?),
            "metrics" => c.metrics = Some(get_bool(k, v)?),
            "logs" => c.logs = Some(get_bool(k, v)?),
            "protocol" => {
                c.protocol = Some(
                    v.as_str()
                        .and_then(Protocol::parse)
                        .ok_or_else(|| invalid(k, "grpc or http/protobuf", v))?,
                )
            }
            "ec_spans" => {
                c.ec_spans = Some(
                    v.as_str()
                        .and_then(EcSpans::parse)
                        .ok_or_else(|| invalid(k, "off, overrun or all", v))?,
                )
            }
            "sample_ratio" => {
                let r = v
                    .as_f64()
                    .filter(|r| (0.0..=1.0).contains(r))
                    .ok_or_else(|| invalid(k, "a number from 0.0 to 1.0", v))?;
                c.sample_ratio = Some(r);
            }
            "endpoint" => {
                let s = v.as_str().ok_or_else(|| invalid(k, "a URL", v))?;
                check_endpoint(s)
                    .map_err(|_| invalid(k, "a URL (ex., http://localhost:4317)", v))?;
                c.endpoint = Some(s.to_owned());
            }
            "service_name" => {
                let s = v
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| invalid(k, "a non-empty string", v))?;
                c.service_name = Some(s.to_owned());
            }
            _ => {
                debug_assert!(!KNOWN_KEYS.contains(&k.as_str()));
                log::warn!("unknown key option.telemetry.{k} is ignored.")
            }
        }
    }
    Ok(c)
}

/// 送り先の URL が読めるか (§4.5)。つながるかどうかは確かめない
pub fn check_endpoint(s: &str) -> JuizResult<()> {
    let u = reqwest::Url::parse(s).map_err(|e| {
        anyhow::Error::from(JuizError::ArgumentError {
            message: format!("{s} is not a URL ({e})"),
        })
    })?;
    if u.host_str().is_none() {
        return Err(anyhow::Error::from(JuizError::ArgumentError {
            message: format!("{s} has no host"),
        }));
    }
    Ok(())
}

/// conf に環境変数と既定値を合わせて決める (§4.3)。`env` は環境変数を読む関数 (テストで差し替える)
pub fn resolve(conf: &TelemetryConf, env: impl Fn(&str) -> Option<String>) -> TelemetrySettings {
    let d = TelemetrySettings::default();
    let env = |k: &str| {
        env(k)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let exporter_off = |k: &str| env(k).is_some_and(|v| v.eq_ignore_ascii_case("none"));

    let mut enable = conf.enable.unwrap_or(d.enable);
    if enable && env("OTEL_SDK_DISABLED").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        log::info!("OTEL_SDK_DISABLED=true turns off option.telemetry.enable.");
        enable = false;
    }
    let protocol = conf.protocol.unwrap_or_else(|| {
        // 信号ごとの OTEL_EXPORTER_OTLP_TRACES_PROTOCOL もあれば先に見る
        match env("OTEL_EXPORTER_OTLP_TRACES_PROTOCOL").or_else(|| env("OTEL_EXPORTER_OTLP_PROTOCOL")) {
            None => d.protocol,
            Some(p) => Protocol::parse(&p).unwrap_or_else(|| {
                log::warn!("OTEL_EXPORTER_OTLP_PROTOCOL={p} is not supported by juiz (grpc or http/protobuf). grpc is used.");
                Protocol::Grpc
            }),
        }
    });
    let sample_ratio = conf.sample_ratio.unwrap_or_else(|| {
        match env("OTEL_TRACES_SAMPLER").as_deref() {
            Some("parentbased_traceidratio") => match env("OTEL_TRACES_SAMPLER_ARG") {
                None => d.sample_ratio,
                Some(a) => match a.parse::<f64>() {
                    Ok(r) if (0.0..=1.0).contains(&r) => r,
                    _ => {
                        log::warn!("OTEL_TRACES_SAMPLER_ARG={a} must be a number from 0.0 to 1.0. Ignored.");
                        d.sample_ratio
                    }
                },
            },
            Some(s) => {
                log::warn!("OTEL_TRACES_SAMPLER={s} is not used by juiz (only parentbased_traceidratio). Ignored.");
                d.sample_ratio
            }
            None => d.sample_ratio,
        }
    });
    TelemetrySettings {
        enable,
        protocol,
        endpoint: conf.endpoint.clone(),
        service_name: conf
            .service_name
            .clone()
            .or_else(|| env("OTEL_SERVICE_NAME")),
        traces: conf.traces.unwrap_or(!exporter_off("OTEL_TRACES_EXPORTER")),
        metrics: conf
            .metrics
            .unwrap_or(!exporter_off("OTEL_METRICS_EXPORTER")),
        logs: conf
            .logs
            .unwrap_or(d.logs && !exporter_off("OTEL_LOGS_EXPORTER")),
        sample_ratio,
        ec_spans: conf.ec_spans.unwrap_or(d.ec_spans),
    }
}

fn telemetry_map_mut(manifest: &mut Value) -> Option<&mut serde_json::Map<String, Value>> {
    let obj = manifest.as_object_mut()?;
    let option = obj.entry("option").or_insert_with(|| jvalue!({}));
    if !option.is_object() {
        *option = jvalue!({});
    }
    let t = option
        .as_object_mut()
        .unwrap()
        .entry("telemetry")
        .or_insert_with(|| jvalue!({}));
    if !t.is_object() {
        *t = jvalue!({});
    }
    t.as_object_mut()
}

/// `--otel` (§4.2)。conf の `option.telemetry.enable` を true にする
pub fn set_enable_option(manifest: &mut Value, enable: bool) {
    if let Some(t) = telemetry_map_mut(manifest) {
        t.insert("enable".to_owned(), jvalue!(enable));
    }
}

/// `--otel-endpoint <URL>` (§4.2)。conf の `option.telemetry.endpoint` を書き換える
pub fn set_endpoint_option(manifest: &mut Value, endpoint: &str) {
    if let Some(t) = telemetry_map_mut(manifest) {
        t.insert("endpoint".to_owned(), jvalue!(endpoint));
    }
}
