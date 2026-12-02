//! メトリクス (docs/spec/telemetry.md §8)。feature `otel` のときだけ
//!
//! 計器 (Histogram・Counter・Gauge) は provider を置いたときに 1 度だけ作り、モジュールの static に持つ。
//! 呼び出しの道筋では、印 (atomic な bool) を見てから、作っておいた属性で足し込むだけにする (§8.1)。
//! 送るのは PeriodicReader の別のスレッド (§4.6)。

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

use opentelemetry::metrics::{Counter, Gauge, Histogram, Meter, MeterProvider as _};
use opentelemetry::{InstrumentationScope, KeyValue, Value as OtelValue};
use opentelemetry_sdk::metrics::SdkMeterProvider;

use super::{BrokerSide, FrameDirection, TopicEvent};

/// 時間の histogram の境界 (秒、§8.1)。ロボットの周期に合わせる
pub const DURATION_BOUNDARIES: [f64; 15] = [
    0.0001, 0.0005, 0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0,
];

/// 大きさの histogram の境界 (バイト、§8.1)。1 KiB から 4 倍ずつ 1 GiB まで
pub const SIZE_BOUNDARIES: [f64; 11] = [
    1024.0,
    4096.0,
    16384.0,
    65536.0,
    262144.0,
    1048576.0,
    4194304.0,
    16777216.0,
    67108864.0,
    268435456.0,
    1073741824.0,
];

/// メトリクスを取るか。呼び出しの道筋はまずここだけを見る (§10.1)
static METERING: AtomicBool = AtomicBool::new(false);

/// 計器 (provider を置いたときに作る)
static INSTRUMENTS: RwLock<Option<Instruments>> = RwLock::new(None);

/// §8.2 の計器
pub(super) struct Instruments {
    pub process_duration: Histogram<f64>,
    pub ec_period: Histogram<f64>,
    pub ec_execution: Histogram<f64>,
    pub ec_lateness: Histogram<f64>,
    pub ec_overrun: Counter<u64>,
    pub ec_rate_target: Gauge<f64>,
    pub broker_duration: Histogram<f64>,
    pub frame_size: Histogram<u64>,
    pub shm_bytes: Counter<u64>,
    pub topic_publish: Counter<u64>,
    pub topic_push_failures: Counter<u64>,
    pub topic_subscriber_dropped: Counter<u64>,
}

impl Instruments {
    fn new(meter: &Meter) -> Self {
        let seconds = |name: &'static str, description: &'static str| {
            meter
                .f64_histogram(name)
                .with_unit("s")
                .with_description(description)
                .with_boundaries(DURATION_BOUNDARIES.to_vec())
                .build()
        };
        Instruments {
            process_duration: seconds(
                "juiz.process.duration",
                "Time of one call of a Process. The count is the number of calls.",
            ),
            ec_period: seconds(
                "juiz.ec.period",
                "Actual period of an execution context (from the start of the previous cycle to the start of this cycle).",
            ),
            ec_execution: seconds(
                "juiz.ec.execution.duration",
                "Time of one cycle of an execution context.",
            ),
            ec_lateness: seconds(
                "juiz.ec.lateness",
                "Delay of the start of a cycle from the scheduled time.",
            ),
            ec_overrun: meter
                .u64_counter("juiz.ec.overrun")
                .with_unit("{cycle}")
                .with_description("Number of cycles that took longer than the period.")
                .build(),
            ec_rate_target: meter
                .f64_gauge("juiz.ec.rate.target")
                .with_unit("Hz")
                .with_description("Rate set to an execution context.")
                .build(),
            broker_duration: seconds(
                "juiz.broker.request.duration",
                "Time of a request through a broker.",
            ),
            frame_size: meter
                .u64_histogram("juiz.broker.frame.size")
                .with_unit("By")
                .with_description(
                    "Size of a JZF1 frame (the body in shared memory is not included).",
                )
                .with_boundaries(SIZE_BOUNDARIES.to_vec())
                .build(),
            shm_bytes: meter
                .u64_counter("juiz.broker.shm.bytes")
                .with_unit("By")
                .with_description("Bytes of bodies passed by shared memory.")
                .build(),
            topic_publish: meter
                .u64_counter("juiz.topic.publish")
                .with_unit("{message}")
                .with_description("Number of values published to a Topic.")
                .build(),
            topic_push_failures: meter
                .u64_counter("juiz.topic.push.failures")
                .with_unit("{failure}")
                .with_description("Number of failed pushes to a subscriber of a Topic.")
                .build(),
            topic_subscriber_dropped: meter
                .u64_counter("juiz.topic.subscriber.dropped")
                .with_unit("{subscriber}")
                .with_description("Number of subscribers removed because pushing kept failing.")
                .build(),
        }
    }
}

/// メトリクスを取っているか
#[inline]
pub(super) fn metering() -> bool {
    METERING.load(Ordering::Acquire)
}

/// 計器があれば f を呼ぶ
#[inline]
pub(super) fn with_instruments(f: impl FnOnce(&Instruments)) {
    if !metering() {
        return;
    }
    if let Ok(g) = INSTRUMENTS.read() {
        if let Some(i) = g.as_ref() {
            f(i)
        }
    }
}

fn set_instruments(i: Option<Instruments>) {
    let on = i.is_some();
    match INSTRUMENTS.write() {
        Ok(mut g) => *g = i,
        Err(p) => *p.into_inner() = i,
    }
    METERING.store(on, Ordering::Release);
}

/// テストなどで、作った provider を直接使う (§4.6)。大域の provider にも置く
pub fn install_meter_provider(provider: SdkMeterProvider) {
    let scope = InstrumentationScope::builder("juiz")
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_schema_url(super::otel::SCHEMA_URL)
        .build();
    set_instruments(Some(Instruments::new(&provider.meter_with_scope(scope))));
    opentelemetry::global::set_meter_provider(provider);
}

/// [`install_meter_provider`] で置いた provider を外す (メトリクスを取らなくなる)。provider の flush は呼んだ側で
pub fn uninstall_meter_provider() {
    set_instruments(None);
    opentelemetry::global::set_meter_provider(
        opentelemetry::metrics::noop::NoopMeterProvider::new(),
    );
}

/// 文字列の属性の値。よく使う名前は割り当てずに作る
pub(super) fn str_value(s: &str) -> OtelValue {
    match s {
        "http" => OtelValue::from("http"),
        "ipc" => OtelValue::from("ipc"),
        "local" => OtelValue::from("local"),
        other => OtelValue::from(other.to_owned()),
    }
}

pub(super) fn frame_size(
    broker_type: &str,
    side: BrokerSide,
    direction: FrameDirection,
    bytes: u64,
) {
    with_instruments(|i| {
        i.frame_size.record(
            bytes,
            &[
                KeyValue::new("juiz.broker.type", str_value(broker_type)),
                KeyValue::new("juiz.broker.side", side.as_str()),
                KeyValue::new("juiz.frame.kind", direction.as_str()),
            ],
        )
    })
}

pub(super) fn shm_bytes(broker_type: &str, bytes: u64) {
    with_instruments(|i| {
        i.shm_bytes.add(
            bytes,
            &[KeyValue::new("juiz.broker.type", str_value(broker_type))],
        )
    })
}

/// Topic の push の失敗・受け手を外したことを数える (§8.2、#301)
pub(super) fn topic_event(event: TopicEvent, topic_name: &str, subscriber: &dyn std::fmt::Display) {
    with_instruments(|i| {
        let topic = KeyValue::new("messaging.destination.name", topic_name.to_owned());
        match event {
            TopicEvent::PushFailed => i.topic_push_failures.add(
                1,
                &[
                    topic,
                    KeyValue::new("juiz.topic.subscriber.id", subscriber.to_string()),
                ],
            ),
            TopicEvent::SubscriberDropped => i.topic_subscriber_dropped.add(1, &[topic]),
        }
    })
}

/// ブローカー越しの要求の時間の属性 (§8.2)。`error.type` は終わったときに足す
pub(super) fn broker_attributes(
    rpc_method: String,
    broker_type: &str,
    side: BrokerSide,
) -> Vec<KeyValue> {
    vec![
        KeyValue::new("rpc.method", rpc_method),
        KeyValue::new("juiz.broker.type", str_value(broker_type)),
        KeyValue::new("juiz.broker.side", side.as_str()),
    ]
}

/// 時間の histogram に足す。失敗したときは `error.type` を足した属性で
pub(super) fn record_duration(
    h: &Histogram<f64>,
    seconds: f64,
    attributes: &[KeyValue],
    error: Option<Cow<'static, str>>,
) {
    match error {
        None => h.record(seconds, attributes),
        Some(e) => {
            let mut a = attributes.to_vec();
            a.push(KeyValue::new("error.type", e));
            h.record(seconds, &a);
        }
    }
}
