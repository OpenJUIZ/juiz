//! telemetry のテスト (docs/spec/telemetry.md §11 の Step 1)

use super::*;
use std::collections::HashMap;

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let m: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |k| m.get(k).cloned()
}

fn no_env(_: &str) -> Option<String> {
    None
}

#[test]
fn conf_absent_is_disabled() {
    let c = telemetry_conf(&jvalue!({"name": "sys"})).unwrap();
    assert!(!c.present);
    let s = resolve(&c, no_env);
    assert_eq!(s, TelemetrySettings::default());
    assert!(!s.enable);
    assert_eq!(s.protocol, Protocol::Grpc);
    assert!(s.traces && s.metrics && !s.logs);
    assert_eq!(s.sample_ratio, 1.0);
    assert_eq!(s.ec_spans, EcSpans::Overrun);
    assert_eq!(s.default_endpoint(), "http://localhost:4317");
}

#[test]
fn conf_all_keys() {
    let m = jvalue!({"option": {"telemetry": {
        "enable": true, "protocol": "http/protobuf", "endpoint": "http://collector:4318",
        "service_name": "robot0", "traces": false, "metrics": false, "logs": true,
        "sample_ratio": 0, "ec_spans": "all"
    }}});
    let s = resolve(&telemetry_conf(&m).unwrap(), no_env);
    assert_eq!(
        s,
        TelemetrySettings {
            enable: true,
            protocol: Protocol::HttpProtobuf,
            endpoint: Some("http://collector:4318".to_owned()),
            service_name: Some("robot0".to_owned()),
            traces: false,
            metrics: false,
            logs: true,
            sample_ratio: 0.0,
            ec_spans: EcSpans::All,
        }
    );
    assert_eq!(s.default_endpoint(), "http://localhost:4318");
    let p = s.to_profile();
    assert_eq!(p["endpoint"], "http://collector:4318");
    assert_eq!(p["protocol"], "http/protobuf");
    assert_eq!(p["ec_spans"], "all");
}

#[test]
fn conf_unknown_key_is_ignored() {
    let m = jvalue!({"option": {"telemetry": {"enable": true, "zzz": 1}}});
    let c = telemetry_conf(&m).unwrap();
    assert_eq!(c.enable, Some(true));
}

#[test]
fn conf_wrong_values_are_errors() {
    for t in [
        jvalue!("yes"),
        jvalue!({"enable": "true"}),
        jvalue!({"traces": 1}),
        jvalue!({"logs": null}),
        jvalue!({"protocol": "http/json"}),
        jvalue!({"protocol": 1}),
        jvalue!({"sample_ratio": 1.5}),
        jvalue!({"sample_ratio": -0.1}),
        jvalue!({"sample_ratio": "0.5"}),
        jvalue!({"ec_spans": "some"}),
        jvalue!({"endpoint": "localhost:4317:x"}),
        jvalue!({"endpoint": "not a url"}),
        jvalue!({"endpoint": 4317}),
        jvalue!({"service_name": ""}),
    ] {
        let m = jvalue!({"option": {"telemetry": t.clone()}});
        assert!(telemetry_conf(&m).is_err(), "{t} must be an error");
        // enable: false でも値の検査はする (§4.4)
        assert!(init(&m, "uuid").is_err(), "{t} must be an error in init");
    }
}

#[test]
fn env_is_used_when_conf_has_no_value() {
    let env = env_of(&[
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
        ("OTEL_SERVICE_NAME", "from_env"),
        ("OTEL_TRACES_SAMPLER", "parentbased_traceidratio"),
        ("OTEL_TRACES_SAMPLER_ARG", "0.25"),
        ("OTEL_TRACES_EXPORTER", "none"),
        ("OTEL_METRICS_EXPORTER", "otlp"),
    ]);
    let c = telemetry_conf(&jvalue!({"option": {"telemetry": {"enable": true}}})).unwrap();
    let s = resolve(&c, &env);
    assert!(s.enable);
    assert_eq!(s.protocol, Protocol::HttpProtobuf);
    assert_eq!(s.service_name.as_deref(), Some("from_env"));
    assert_eq!(s.sample_ratio, 0.25);
    assert!(!s.traces);
    assert!(s.metrics);
    // endpoint は opentelemetry-otlp に任せる (OTEL_EXPORTER_OTLP_*_ENDPOINT を読む)
    assert_eq!(s.endpoint, None);

    // conf が環境変数より強い (§4.3)
    let c = telemetry_conf(&jvalue!({"option": {"telemetry": {
        "enable": true, "protocol": "grpc", "service_name": "conf", "sample_ratio": 0.5, "traces": true
    }}}))
    .unwrap();
    let s = resolve(&c, &env);
    assert_eq!(s.protocol, Protocol::Grpc);
    assert_eq!(s.service_name.as_deref(), Some("conf"));
    assert_eq!(s.sample_ratio, 0.5);
    assert!(s.traces);
}

#[test]
fn env_wrong_values_are_ignored() {
    let env = env_of(&[
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/json"),
        ("OTEL_TRACES_SAMPLER", "parentbased_traceidratio"),
        ("OTEL_TRACES_SAMPLER_ARG", "2"),
    ]);
    let s = resolve(&TelemetryConf::default(), &env);
    assert_eq!(s.protocol, Protocol::Grpc);
    assert_eq!(s.sample_ratio, 1.0);
    let s = resolve(
        &TelemetryConf::default(),
        env_of(&[("OTEL_TRACES_SAMPLER", "always_off")]),
    );
    assert_eq!(s.sample_ratio, 1.0);
}

#[test]
fn sdk_disabled_turns_off_enable() {
    let c = telemetry_conf(&jvalue!({"option": {"telemetry": {"enable": true}}})).unwrap();
    assert!(!resolve(&c, env_of(&[("OTEL_SDK_DISABLED", "true")])).enable);
    assert!(resolve(&c, env_of(&[("OTEL_SDK_DISABLED", "false")])).enable);
    // enable の向きには効かない (§4.3)
    let c = TelemetryConf::default();
    assert!(!resolve(&c, env_of(&[("OTEL_SDK_DISABLED", "false")])).enable);
}

#[test]
fn args_override_conf() {
    let mut m = jvalue!({"option": {"telemetry": {"enable": false, "endpoint": "http://a:4317"}}});
    set_enable_option(&mut m, true);
    set_endpoint_option(&mut m, "http://b:4317");
    let c = telemetry_conf(&m).unwrap();
    assert_eq!(c.enable, Some(true));
    assert_eq!(c.endpoint.as_deref(), Some("http://b:4317"));
    // option が無い conf にも足せる
    let mut m = jvalue!({"name": "sys"});
    set_enable_option(&mut m, true);
    assert_eq!(m["option"]["telemetry"]["enable"], true);
}

#[test]
fn init_returns_settings_only_when_written() {
    assert_eq!(init(&jvalue!({"name": "sys"}), "u").unwrap(), None);
    let s = init(
        &jvalue!({"option": {"telemetry": {"enable": false, "sample_ratio": 0.1}}}),
        "u",
    )
    .unwrap()
    .unwrap();
    assert!(!s.enable);
    assert_eq!(s.sample_ratio, 0.1);
}

#[test]
fn resource_info_defaults() {
    let s = TelemetrySettings::default();
    let r = resource_info(&jvalue!({"name": "cam", "namespace": "/robot1/"}), "u1", &s);
    assert_eq!(r.service_name, "robot1/cam");
    assert_eq!(r.namespace.as_deref(), Some("robot1"));
    assert_eq!(r.system_name.as_deref(), Some("cam"));
    assert_eq!(r.instance_id, "u1");
    let r = resource_info(&jvalue!({}), "u1", &s);
    assert_eq!(r.service_name, "juiz");
    assert_eq!(r.namespace, None);
    let r = resource_info(
        &jvalue!({"name": "cam", "package": {"name": "cam_app", "version": "1.2.0"}}),
        "u1",
        &TelemetrySettings {
            service_name: Some("given".to_owned()),
            ..Default::default()
        },
    );
    assert_eq!(r.service_name, "given");
    assert_eq!(r.package_name.as_deref(), Some("cam_app"));
    assert_eq!(r.package_version.as_deref(), Some("1.2.0"));
}

#[test]
fn juiz_logger_follows_the_level_of_env_logger() {
    // OTel の有無によらず、段階は env_logger (RUST_LOG) のもの (§9)
    let l = JuizLogger::new(
        crate::env_logger::Builder::new()
            .filter_level(log::LevelFilter::Warn)
            .is_test(true)
            .build(),
    );
    assert_eq!(l.filter(), log::LevelFilter::Warn);
    let meta = |level| log::Metadata::builder().level(level).target("t").build();
    assert!(log::Log::enabled(&l, &meta(log::Level::Warn)));
    assert!(!log::Log::enabled(&l, &meta(log::Level::Info)));
    // 橋が無くても落ちない
    log::Log::log(
        &l,
        &log::Record::builder()
            .level(log::Level::Warn)
            .target("t")
            .args(format_args!("w"))
            .build(),
    );
    log::Log::flush(&l);
}

#[cfg(not(feature = "otel"))]
#[test]
fn noop_types_are_zero_sized() {
    // feature が無いビルドでは、Process に足す値も span も大きさ 0 (§3.2)
    assert_eq!(std::mem::size_of::<ProcessSpanInfo>(), 0);
    assert_eq!(std::mem::size_of::<ProcessSpan>(), 0);
    assert_eq!(std::mem::size_of::<EcScope>(), 0);
    assert_eq!(std::mem::size_of::<ConnectionSpanInfo>(), 0);
    assert_eq!(std::mem::size_of::<ConnectionSpan>(), 0);
    assert_eq!(std::mem::size_of::<TopicReceive>(), 0);
    assert_eq!(std::mem::size_of::<TraceContext>(), 0);
    assert_eq!(std::mem::size_of::<TraceContextGuard>(), 0);
    assert_eq!(std::mem::size_of::<BrokerSpan>(), 0);
    // enable: true でも警告を出して起動は止めない (§4.4)
    let s = init(&jvalue!({"option": {"telemetry": {"enable": true}}}), "u").unwrap();
    assert!(s.unwrap().enable);
}

/// in-memory の exporter で Process の span を確かめる (feature otel のときだけ)
#[cfg(feature = "otel")]
mod otel_spans {
    use super::super::otel::error_type;
    use super::*;
    use crate::processes::process_new;
    use juiz_sdk::anyhow;
    use opentelemetry::trace::{SpanId, SpanKind, Status};
    use opentelemetry_sdk::error::OTelSdkResult;
    use opentelemetry_sdk::trace::{Sampler, SdkTracerProvider, SpanData, SpanExporter};
    use std::sync::{Arc, Mutex};

    /// 大域の provider を使うので、このモジュールのテストは 1 つずつ動かす
    static SERIAL: Mutex<()> = Mutex::new(());

    #[derive(Debug, Clone, Default)]
    struct Collector(Arc<Mutex<Vec<SpanData>>>);

    impl SpanExporter for Collector {
        async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
            self.0.lock().unwrap().extend(batch);
            Ok(())
        }
    }

    /// provider を置いて f を動かし、`prefix` で始まる名前の Process の span を返す。
    /// ほかのテストが同時に動かす Process の span が混ざるので、名前で絞る
    fn collect(sampler: Sampler, prefix: &str, f: impl FnOnce()) -> Vec<SpanData> {
        collect_all(sampler, f)
            .into_iter()
            .filter(|s| {
                s.name
                    .split(' ')
                    .nth(1)
                    .is_some_and(|n| n.starts_with(prefix))
            })
            .collect()
    }

    /// provider を置いて f を動かし、出た span をすべて返す
    fn collect_all(sampler: Sampler, f: impl FnOnce()) -> Vec<SpanData> {
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let c = Collector::default();
        let provider = SdkTracerProvider::builder()
            .with_sampler(sampler)
            .with_simple_exporter(c.clone())
            .build();
        install_tracer_provider(provider.clone());
        f();
        uninstall_tracer_provider();
        let _ = provider.shutdown();
        let spans = c.0.lock().unwrap().clone();
        spans
    }

    fn attr<'a>(s: &'a SpanData, key: &str) -> Option<&'a opentelemetry::Value> {
        s.attributes
            .iter()
            .find(|kv| kv.key.as_str() == key)
            .map(|kv| &kv.value)
    }

    fn inc(args: CapsuleMap) -> JuizResult<Capsule> {
        let v = args.get("v")?.lock_as_value(|v| v.as_i64().unwrap_or(0))?;
        Ok(jvalue!(v + 1).into())
    }

    fn one() -> CapsuleMap {
        let mut m = CapsuleMap::new();
        m.insert("v".to_owned(), jvalue!(1).into());
        m
    }

    fn new_inc(name: &str) -> ProcessPtr {
        let m = ProcessManifest::new("otel_inc")
            .name(name)
            .use_memo(true)
            .add_int_arg("v", "input", 0);
        ProcessPtr::new(process_new(m, inc).unwrap())
    }

    #[test]
    fn call_makes_a_span_with_attributes() {
        let p = new_inc("otelcall0");
        let spans = collect(Sampler::AlwaysOn, "otelcall0", || {
            p.lock().unwrap().call(one()).unwrap();
        });
        assert_eq!(spans.len(), 1, "{spans:?}");
        let s = &spans[0];
        assert_eq!(s.name, "process.call otelcall0");
        assert_eq!(s.span_kind, SpanKind::Internal);
        assert_eq!(s.parent_span_id, SpanId::INVALID);
        assert_eq!(s.status, Status::Unset);
        assert_eq!(attr(s, "juiz.process.operation").unwrap().as_str(), "call");
        assert_eq!(
            attr(s, "juiz.process.type_name").unwrap().as_str(),
            "otel_inc"
        );
        assert_eq!(attr(s, "juiz.process.class").unwrap().as_str(), "process");
        let id: String = p.identifier().into();
        assert_eq!(attr(s, "juiz.process.id").unwrap().as_str(), id.as_str());
        assert!(attr(s, "juiz.process.language").is_some());
        assert!(attr(s, "juiz.process.composite").is_none());
        assert!(attr(s, "juiz.container.id").is_none());
        assert_eq!(s.instrumentation_scope.name(), "juiz");
    }

    #[test]
    fn nested_entries_of_the_same_process_make_one_span() {
        let p = new_inc("otelexec0");
        let spans = collect(Sampler::AlwaysOn, "otelexec0", || {
            // execute → invoke → call で span 1 つ (§6.2)
            p.lock().unwrap().execute().unwrap();
            // 2 回目は memo を使う
            p.lock().unwrap().invoke().unwrap();
            // call_partial → call も 1 つ
            p.lock().unwrap().call_partial(CapsuleMap::new()).unwrap();
        });
        let names: Vec<&str> = spans.iter().map(|s| s.name.as_ref()).collect();
        assert_eq!(
            names,
            vec![
                "process.execute otelexec0",
                "process.invoke otelexec0",
                "process.call_partial otelexec0"
            ]
        );
        assert!(attr(&spans[0], "juiz.process.memo_hit").is_none());
        assert_eq!(
            attr(&spans[1], "juiz.process.memo_hit").unwrap(),
            &opentelemetry::Value::Bool(true)
        );
    }

    #[test]
    fn process_called_in_a_body_is_a_child() {
        static CHILD: std::sync::OnceLock<ProcessPtr> = std::sync::OnceLock::new();
        CHILD.get_or_init(|| new_inc("otelchild0"));
        fn parent_body(_: CapsuleMap) -> JuizResult<Capsule> {
            CHILD.get().unwrap().lock()?.call(one())?;
            Ok(jvalue!(0).into())
        }
        let parent_m = ProcessManifest::new("otel_parent").name("otelparent0");
        let parent = ProcessPtr::new(process_new(parent_m, parent_body).unwrap());
        let spans = collect(Sampler::AlwaysOn, "otel", || {
            parent.lock().unwrap().call(CapsuleMap::new()).unwrap();
        });
        let p = spans
            .iter()
            .find(|s| s.name == "process.call otelparent0")
            .unwrap();
        let c = spans
            .iter()
            .find(|s| s.name == "process.call otelchild0")
            .unwrap();
        assert_eq!(c.parent_span_id, p.span_context.span_id());
        assert_eq!(c.span_context.trace_id(), p.span_context.trace_id());
    }

    #[test]
    fn error_sets_status_and_error_type() {
        fn fail(_: CapsuleMap) -> JuizResult<Capsule> {
            Err(anyhow::Error::from(
                JuizError::ProcessCanNotFoundByIdError { id: "x".to_owned() },
            ))
        }
        let m = ProcessManifest::new("otel_fail").name("otelfail0");
        let p = ProcessPtr::new(process_new(m, fail).unwrap());
        let spans = collect(Sampler::AlwaysOn, "otelfail0", || {
            assert!(p.lock().unwrap().call(CapsuleMap::new()).is_err());
        });
        assert_eq!(spans.len(), 1);
        assert!(matches!(spans[0].status, Status::Error { .. }));
        assert_eq!(
            attr(&spans[0], "error.type").unwrap().as_str(),
            "ProcessCanNotFoundByIdError"
        );
        assert_eq!(error_type(&anyhow::anyhow!("plain")), "_OTHER");
    }

    #[test]
    fn not_sampled_spans_are_not_sent() {
        let p = new_inc("otelsample0");
        let spans = collect(
            Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(0.0))),
            "otelsample0",
            || {
                for _ in 0..10 {
                    p.lock().unwrap().call(CapsuleMap::new()).unwrap();
                }
            },
        );
        assert!(spans.is_empty());
    }

    #[test]
    fn no_span_inside_ec_scope() {
        let p = new_inc("otelec0");
        let spans = collect(Sampler::AlwaysOn, "otelec0", || {
            {
                let _ec = ec_scope();
                p.lock().unwrap().execute().unwrap();
            }
            p.lock().unwrap().call(CapsuleMap::new()).unwrap();
        });
        let names: Vec<&str> = spans.iter().map(|s| s.name.as_ref()).collect();
        assert_eq!(names, vec!["process.call otelec0"]);
    }

    #[test]
    fn no_span_without_provider() {
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let p = new_inc("otelnone0");
        let span = process_span(
            &ProcessSpanInfo::new(&ProcessManifest::new("x").name("x"), &p.identifier()),
            ProcessOperation::Call,
        );
        assert!(span.is_none_for_test());
    }

    // ---- Step 2 (#712): Connection・Topic・スレッドをまたぐ文脈 (§6.3・§6.4・§7.6) ----

    use crate::connections::connect;
    use crate::topics::TopicPtr;
    use juiz_sdk::connections::{ConnectionManifest, ConnectionType};

    fn link(src: &ProcessPtr, dst: &ProcessPtr, arg: &str, t: ConnectionType) {
        let m = ConnectionManifest::new(t, src.identifier(), arg.to_owned(), dst.identifier());
        connect(src.clone(), dst.clone(), &m).unwrap();
    }

    fn find<'a>(spans: &'a [SpanData], name: &str) -> &'a SpanData {
        spans
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name} is not in {:?}", names_of(spans)))
    }

    fn names_of(spans: &[SpanData]) -> Vec<String> {
        spans.iter().map(|s| s.name.to_string()).collect()
    }

    fn is_child(c: &SpanData, p: &SpanData) {
        assert_eq!(
            c.parent_span_id,
            p.span_context.span_id(),
            "{} under {}",
            c.name,
            p.name
        );
        assert_eq!(c.span_context.trace_id(), p.span_context.trace_id());
    }

    #[test]
    fn push_connection_is_between_upstream_and_downstream() {
        let a = new_inc("o2pusha");
        let b = new_inc("o2pushb");
        link(&a, &b, "v", ConnectionType::Push);
        let spans = collect(Sampler::AlwaysOn, "o2push", || {
            a.lock().unwrap().execute().unwrap();
        });
        let pa = find(&spans, "process.execute o2pusha");
        let c = find(&spans, "connection.push o2pusha->o2pushb.v");
        let pb = find(&spans, "process.push_by o2pushb");
        assert_eq!(pa.parent_span_id, SpanId::INVALID);
        is_child(c, pa);
        is_child(pb, c);
        assert_eq!(c.span_kind, SpanKind::Internal);
        assert_eq!(attr(c, "juiz.connection.type").unwrap().as_str(), "push");
        assert_eq!(attr(c, "juiz.connection.arg_name").unwrap().as_str(), "v");
        let src: String = a.identifier().into();
        let dst: String = b.identifier().into();
        assert_eq!(
            attr(c, "juiz.connection.source.id").unwrap().as_str(),
            src.as_str()
        );
        assert_eq!(
            attr(c, "juiz.connection.destination.id").unwrap().as_str(),
            dst.as_str()
        );
        assert!(attr(c, "juiz.connection.id")
            .unwrap()
            .as_str()
            .starts_with("connection://"));
        assert!(attr(c, "juiz.connection.case_matched").is_none());
        assert_eq!(c.status, Status::Unset);
    }

    #[test]
    fn pull_connection_is_between_downstream_and_upstream() {
        let a = new_inc("o2pulla");
        let b = new_inc("o2pullb");
        link(&a, &b, "v", ConnectionType::Pull);
        let spans = collect(Sampler::AlwaysOn, "o2pull", || {
            b.lock().unwrap().invoke().unwrap();
        });
        let pb = find(&spans, "process.invoke o2pullb");
        let c = find(&spans, "connection.pull o2pulla->o2pullb.v");
        let pa = find(&spans, "process.invoke o2pulla");
        is_child(c, pb);
        is_child(pa, c);
        assert_eq!(attr(c, "juiz.connection.type").unwrap().as_str(), "pull");
        // Pull の接続は送る側 (上流の execute) で span を作らない
        let spans = collect(Sampler::AlwaysOn, "o2pull", || {
            a.lock().unwrap().execute().unwrap();
        });
        assert_eq!(names_of(&spans), vec!["process.execute o2pulla"]);
    }

    #[test]
    fn topic_publish_links_to_subscribers() {
        let topic = TopicPtr::new("o2ns/topic", uuid::Uuid::new_v4());
        let tp = topic.process_ptr();
        let p = new_inc("o2pub");
        let s1 = new_inc("o2sub1");
        let s2 = new_inc("o2sub2");
        link(&p, &tp, "input", ConnectionType::Push);
        link(&tp, &s1, "v", ConnectionType::Push);
        link(&tp, &s2, "v", ConnectionType::Push);
        let spans = collect(Sampler::AlwaysOn, "o2", || {
            p.lock().unwrap().execute().unwrap();
        });
        // Topic の前後に connection の span は作らない
        assert!(
            !spans.iter().any(|s| s.name.starts_with("connection.")),
            "{:?}",
            names_of(&spans)
        );
        let pp = find(&spans, "process.execute o2pub");
        let publish = find(&spans, "topic.publish o2ns/topic");
        is_child(publish, pp);
        assert_eq!(publish.span_kind, SpanKind::Producer);
        assert_eq!(attr(publish, "messaging.system").unwrap().as_str(), "juiz");
        assert_eq!(
            attr(publish, "messaging.destination.name")
                .unwrap()
                .as_str(),
            "o2ns/topic"
        );
        assert_eq!(
            attr(publish, "messaging.operation.type").unwrap().as_str(),
            "send"
        );
        assert_eq!(
            attr(publish, "messaging.destination.subscription.count").unwrap(),
            &opentelemetry::Value::I64(2)
        );
        assert!(attr(publish, "juiz.process.id").is_none());
        for name in ["process.push_by o2sub1", "process.push_by o2sub2"] {
            let sub = find(&spans, name);
            // 受け手は新しいトレースの根で、publish への link を 1 つ持つ
            assert_eq!(sub.parent_span_id, SpanId::INVALID, "{name}");
            assert_ne!(sub.span_context.trace_id(), publish.span_context.trace_id());
            assert_eq!(sub.links.links.len(), 1, "{name}");
            assert_eq!(sub.links.links[0].span_context, publish.span_context);
            assert_eq!(
                attr(sub, "messaging.operation.type").unwrap().as_str(),
                "process"
            );
            assert_eq!(
                attr(sub, "messaging.destination.name").unwrap().as_str(),
                "o2ns/topic"
            );
            // 受け手の中は受け手のトレース
            assert_eq!(
                attr(sub, "juiz.process.operation").unwrap().as_str(),
                "push_by"
            );
        }
        // 受け手どうしは別のトレース
        assert_ne!(
            find(&spans, "process.push_by o2sub1")
                .span_context
                .trace_id(),
            find(&spans, "process.push_by o2sub2")
                .span_context
                .trace_id()
        );
        // 受け手の後の publish した側の span は publish した側のトレースに戻る
        assert_eq!(pp.parent_span_id, SpanId::INVALID);
    }

    #[test]
    fn topic_from_other_system_is_received() {
        let topic = TopicPtr::new("o3topic", uuid::Uuid::new_v4());
        let tp = topic.process_ptr();
        let s1 = new_inc("o3sub");
        link(&tp, &s1, "v", ConnectionType::Push);
        let spans = collect(Sampler::AlwaysOn, "o3", || {
            topic
                .push(jvalue!(1).into(), Some(uuid::Uuid::new_v4()))
                .unwrap();
            // ローカルの push (System の外の口からの publish) は publish
            topic.push(jvalue!(2).into(), None).unwrap();
            topic.push_from_external(jvalue!(3).into(), "ext").unwrap();
        });
        let names = names_of(&spans);
        assert_eq!(
            names
                .iter()
                .filter(|n| n.starts_with("topic."))
                .collect::<Vec<_>>(),
            vec![
                "topic.receive o3topic",
                "topic.publish o3topic",
                "topic.receive o3topic"
            ]
        );
        let tops: Vec<&SpanData> = spans
            .iter()
            .filter(|s| s.name.starts_with("topic."))
            .collect();
        assert_eq!(tops[0].span_kind, SpanKind::Consumer);
        assert_eq!(
            attr(tops[0], "messaging.operation.type").unwrap().as_str(),
            "receive"
        );
        assert!(attr(tops[0], "messaging.destination.subscription.count").is_none());
        let subs: Vec<&SpanData> = spans
            .iter()
            .filter(|s| s.name == "process.push_by o3sub")
            .collect();
        assert_eq!(subs.len(), 3);
        for (sub, top) in subs.iter().zip(tops.iter()) {
            assert_eq!(sub.links.links[0].span_context, top.span_context);
        }
    }

    #[test]
    fn nested_topics_count_their_own_subscribers() {
        // o4pub → t1 → o4mid → t2 → (o4end1, o4end2)
        let t1 = TopicPtr::new("o4t1", uuid::Uuid::new_v4());
        let t2 = TopicPtr::new("o4t2", uuid::Uuid::new_v4());
        let p = new_inc("o4pub");
        let mid = new_inc("o4mid");
        let e1 = new_inc("o4end1");
        let e2 = new_inc("o4end2");
        link(&p, &t1.process_ptr(), "input", ConnectionType::Push);
        link(&t1.process_ptr(), &mid, "v", ConnectionType::Push);
        link(&mid, &t2.process_ptr(), "input", ConnectionType::Push);
        link(&t2.process_ptr(), &e1, "v", ConnectionType::Push);
        link(&t2.process_ptr(), &e2, "v", ConnectionType::Push);
        let spans = collect(Sampler::AlwaysOn, "o4", || {
            p.lock().unwrap().execute().unwrap();
        });
        let count =
            |n: &str| attr(find(&spans, n), "messaging.destination.subscription.count").cloned();
        assert_eq!(
            count("topic.publish o4t1"),
            Some(opentelemetry::Value::I64(1))
        );
        assert_eq!(
            count("topic.publish o4t2"),
            Some(opentelemetry::Value::I64(2))
        );
        let mid_s = find(&spans, "process.push_by o4mid");
        is_child(find(&spans, "topic.publish o4t2"), mid_s);
    }

    #[test]
    fn trace_context_crosses_threads() {
        static CHILD: std::sync::OnceLock<ProcessPtr> = std::sync::OnceLock::new();
        CHILD.get_or_init(|| new_inc("o5child"));
        fn parent_body(_: CapsuleMap) -> JuizResult<Capsule> {
            let cx = TraceContext::current();
            std::thread::spawn(move || {
                let _g = cx.attach();
                CHILD.get().unwrap().lock().unwrap().call(one()).unwrap();
            })
            .join()
            .unwrap();
            // 運ばなければ別のトレースの根になる
            std::thread::spawn(|| {
                CHILD.get().unwrap().lock().unwrap().call(one()).unwrap();
            })
            .join()
            .unwrap();
            Ok(jvalue!(0).into())
        }
        let parent_m = ProcessManifest::new("otel_parent").name("o5parent");
        let parent = ProcessPtr::new(process_new(parent_m, parent_body).unwrap());
        let spans = collect(Sampler::AlwaysOn, "o5", || {
            parent.lock().unwrap().call(CapsuleMap::new()).unwrap();
        });
        let p = find(&spans, "process.call o5parent");
        let children: Vec<&SpanData> = spans
            .iter()
            .filter(|s| s.name == "process.call o5child")
            .collect();
        assert_eq!(children.len(), 2);
        is_child(children[0], p);
        assert_eq!(children[1].parent_span_id, SpanId::INVALID);
    }

    /// 言語の SDK へ渡す文脈 (§6.7、Step 8 #718): Process の中では今の span を、外では何も書かない
    #[test]
    fn trace_context_injects_the_current_span() {
        static SEEN: Mutex<Vec<HashMap<String, String>>> = Mutex::new(Vec::new());
        fn body(_: CapsuleMap) -> JuizResult<Capsule> {
            let mut h = HashMap::new();
            TraceContext::current().inject(|k, v| {
                h.insert(k.to_owned(), v);
            });
            SEEN.lock().unwrap().push(h);
            Ok(jvalue!(0).into())
        }
        let m = ProcessManifest::new("otel_inject").name("o5inject").use_memo(false);
        let p = ProcessPtr::new(process_new(m, body).unwrap());
        let spans = collect(Sampler::AlwaysOn, "o5inject", || {
            p.lock().unwrap().call(CapsuleMap::new()).unwrap();
            // 外 (span が無い) では書かない
            let mut outside = HashMap::new();
            TraceContext::current().inject(|k, v| {
                outside.insert(k.to_owned(), v);
            });
            assert!(outside.is_empty(), "{outside:?}");
        });
        let s = find(&spans, "process.call o5inject");
        let seen = SEEN.lock().unwrap().pop().expect("body is called");
        assert_eq!(
            seen.get("traceparent").map(String::as_str),
            Some(
                format!(
                    "00-{}-{}-01",
                    s.span_context.trace_id(),
                    s.span_context.span_id()
                )
                .as_str()
            )
        );
    }

    #[test]
    fn no_connection_span_inside_ec_scope() {
        let a = new_inc("o6eca");
        let b = new_inc("o6ecb");
        link(&a, &b, "v", ConnectionType::Push);
        let spans = collect(Sampler::AlwaysOn, "o6", || {
            let _ec = ec_scope();
            a.lock().unwrap().execute().unwrap();
        });
        assert!(spans.is_empty(), "{:?}", names_of(&spans));
    }

    // ---- Step 3 (#713): ブローカーの CLIENT・SERVER の span と文脈の読み書き (§6.6・§7)

    fn request<'a>(class_name: &'a str, function_name: &'a str, id: &'a str) -> BrokerRequest<'a> {
        BrokerRequest {
            broker_type: "http",
            method: BrokerMethod::Update,
            class_name,
            function_name,
            identifier: Some(id),
        }
    }

    /// CLIENT span の文脈をヘッダの表に書き出す
    fn injected(span: &BrokerSpan) -> HashMap<String, String> {
        let mut h = HashMap::new();
        span.inject(|k, v| {
            h.insert(k.to_owned(), v);
        });
        h
    }

    fn extract_from(h: &HashMap<String, String>) -> TraceContext {
        TraceContext::extract(|k| h.get(k).map(String::as_str))
    }

    /// 別のスレッド (受ける側) で SERVER span を作り、その中で p を呼ぶ
    fn serve(remote: TraceContext, req_function: &'static str, known: bool, p: ProcessPtr) {
        std::thread::spawn(move || {
            let s = broker_server_span(
                &request("process", req_function, "o7target"),
                || known,
                remote,
            );
            let r = p.lock().unwrap().call(one());
            s.record(&r);
        })
        .join()
        .unwrap();
    }

    fn by_target(spans: &[SpanData], target: &str) -> Vec<SpanData> {
        spans
            .iter()
            .filter(|s| attr(s, "juiz.target.id").is_some_and(|v| v.as_str() == target))
            .cloned()
            .collect()
    }

    #[test]
    fn broker_spans_join_client_and_server() {
        let p = new_inc("o7srv");
        let mut headers = HashMap::new();
        let spans = collect_all(Sampler::AlwaysOn, || {
            let client = broker_client_span(
                &request("process", "call", "o7target"),
                Some(("localhost", 8000)),
            );
            headers = injected(&client);
            serve(extract_from(&headers), "call", true, p.clone());
        });
        let tp = headers.get("traceparent").expect("traceparent is written");
        let parts: Vec<&str> = tp.split('-').collect();
        assert_eq!(parts.len(), 4, "{tp}");
        assert_eq!(parts[0], "00");
        assert_eq!(parts[3], "01");

        let broker = by_target(&spans, "o7target");
        let client = broker
            .iter()
            .find(|s| s.span_kind == SpanKind::Client)
            .expect("client span");
        let server = broker
            .iter()
            .find(|s| s.span_kind == SpanKind::Server)
            .expect("server span");
        assert_eq!(client.name, "process/call");
        assert_eq!(server.name, "process/call");
        assert_eq!(parts[1], client.span_context.trace_id().to_string());
        assert_eq!(parts[2], client.span_context.span_id().to_string());
        is_child(server, client);
        assert!(server.parent_span_is_remote);
        for s in [client, server] {
            assert_eq!(attr(s, "rpc.system.name").unwrap().as_str(), "juiz");
            assert_eq!(attr(s, "rpc.method").unwrap().as_str(), "process/call");
            assert_eq!(attr(s, "juiz.broker.type").unwrap().as_str(), "http");
            assert_eq!(attr(s, "juiz.broker.method").unwrap().as_str(), "update");
            assert!(attr(s, "rpc.system").is_none());
            assert!(attr(s, "rpc.service").is_none());
        }
        assert_eq!(
            attr(client, "server.address").unwrap().as_str(),
            "localhost"
        );
        assert_eq!(
            attr(client, "server.port"),
            Some(&opentelemetry::Value::I64(8000))
        );
        assert!(attr(server, "server.address").is_none());
        // 受ける側で呼んだ Process は SERVER span の子
        is_child(find(&spans, "process.call o7srv"), server);
    }

    #[test]
    fn unknown_function_is_not_used_as_span_name() {
        let p = new_inc("o8srv");
        let spans = collect_all(Sampler::AlwaysOn, || {
            serve(
                TraceContext::default(),
                "no_such_function",
                false,
                p.clone(),
            );
        });
        let server = &by_target(&spans, "o7target")[0];
        assert_eq!(server.name, "juiz");
        assert_eq!(attr(server, "rpc.method").unwrap().as_str(), "_OTHER");
        assert_eq!(
            attr(server, "rpc.method_original").unwrap().as_str(),
            "process/no_such_function"
        );
    }

    #[test]
    fn missing_or_broken_traceparent_makes_a_new_root() {
        for h in [
            HashMap::new(),
            HashMap::from([("traceparent".to_owned(), "00-zzz-yyy-01".to_owned())]),
            HashMap::from([(
                "traceparent".to_owned(),
                "00-00000000000000000000000000000000-0000000000000000-01".to_owned(),
            )]),
        ] {
            let p = new_inc("o9srv");
            let spans = collect_all(Sampler::AlwaysOn, || {
                // 受ける側のスレッドに残っている文脈も親にしない
                let _outer = broker_client_span(&request("system", "profile", "o9outer"), None);
                let remote = extract_from(&h);
                let s =
                    broker_server_span(&request("process", "call", "o7target"), || true, remote);
                p.lock().unwrap().call(one()).unwrap();
                drop(s);
            });
            let server = &by_target(&spans, "o7target")[0];
            assert_eq!(server.parent_span_id, SpanId::INVALID, "{h:?}");
            is_child(find(&spans, "process.call o9srv"), server);
        }
    }

    #[test]
    fn not_sampled_remote_parent_is_followed() {
        let p = new_inc("o10srv");
        let h = HashMap::from([(
            "traceparent".to_owned(),
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-00".to_owned(),
        )]);
        let spans = collect_all(Sampler::ParentBased(Box::new(Sampler::AlwaysOn)), || {
            serve(extract_from(&h), "call", true, p.clone())
        });
        assert!(by_target(&spans, "o7target").is_empty());
        assert!(!names_of(&spans).contains(&"process.call o10srv".to_owned()));
    }

    #[test]
    fn tracestate_is_carried() {
        let h = HashMap::from([
            (
                "traceparent".to_owned(),
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_owned(),
            ),
            ("tracestate".to_owned(), "vendor=abc".to_owned()),
        ]);
        let mut out = HashMap::new();
        collect_all(Sampler::AlwaysOn, || {
            let s = broker_server_span(
                &request("process", "call", "o11"),
                || true,
                extract_from(&h),
            );
            // 受けた要求の中からさらに別の System を呼ぶ
            let c = broker_client_span(&request("process", "call", "o11next"), None);
            out = injected(&c);
            drop(c);
            drop(s);
        });
        assert_eq!(
            out.get("tracestate").map(String::as_str),
            Some("vendor=abc")
        );
        assert!(out["traceparent"].starts_with("00-4bf92f3577b34da6a3ce929d0e0e4736-"));
    }

    #[test]
    fn no_broker_span_inside_ec_scope_or_without_provider() {
        let h = HashMap::from([(
            "traceparent".to_owned(),
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_owned(),
        )]);
        {
            // provider を置いていなければ、書かず、読んでも使わない (§7.1)
            let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
            let none = broker_client_span(&request("process", "call", "o12"), None);
            assert!(injected(&none).is_empty());
            assert!(extract_from(&h).is_empty_for_test());
        }
        let spans = collect_all(Sampler::AlwaysOn, || {
            let _ec = ec_scope();
            let c = broker_client_span(&request("process", "call", "o12"), None);
            assert!(injected(&c).is_empty());
        });
        assert!(by_target(&spans, "o12").is_empty());
    }

    // ---- Step 4 (#714): JZF1 フレームの trace (§7.3)

    fn request_frame() -> crate::brokers::frame::OutgoingFrame {
        let mut m = CapsuleMap::new();
        m.set_param("method_name", "update");
        crate::brokers::frame::OutgoingFrame::request(1, &m).unwrap()
    }

    /// フレームのバイト列にして読み直したヘッダ
    fn sent(frame: &crate::brokers::frame::OutgoingFrame) -> crate::brokers::frame::FrameHeader {
        let mut buf = Vec::new();
        frame.write_to(&mut buf).unwrap();
        crate::brokers::frame::read_frame(&mut buf.as_slice(), &Default::default())
            .unwrap()
            .header
    }

    #[test]
    fn frame_trace_joins_client_and_server() {
        use crate::brokers::frame::{remote_trace_context, set_frame_trace};
        let p = new_inc("o15srv");
        let mut header = None;
        let spans = collect_all(Sampler::AlwaysOn, || {
            let client = broker_client_span(&request("process", "call", "o15target"), None);
            let mut frame = request_frame();
            set_frame_trace(&mut frame, &client);
            let h = sent(&frame);
            let remote = remote_trace_context(&h);
            header = Some(h);
            std::thread::spawn(move || {
                let s =
                    broker_server_span(&request("process", "call", "o15target"), || true, remote);
                p.lock().unwrap().call(one()).unwrap();
                drop(s);
            })
            .join()
            .unwrap();
        });
        let trace = header.unwrap().trace.expect("trace is written");
        assert!(trace.traceparent.starts_with("00-"));
        assert_eq!(trace.tracestate, None);
        let broker = by_target(&spans, "o15target");
        let client = broker
            .iter()
            .find(|s| s.span_kind == SpanKind::Client)
            .unwrap();
        let server = broker
            .iter()
            .find(|s| s.span_kind == SpanKind::Server)
            .unwrap();
        is_child(server, client);
        assert!(server.parent_span_is_remote);
        is_child(find(&spans, "process.call o15srv"), server);
    }

    #[test]
    fn frame_trace_rules() {
        use crate::brokers::frame::{
            remote_trace_context, set_frame_trace, FrameKind, FrameTrace, OutgoingFrame,
            MAX_TRACESTATE_LEN,
        };
        let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let with = |tracestate: &str| {
            let h = HashMap::from([
                ("traceparent".to_owned(), tp.to_owned()),
                ("tracestate".to_owned(), tracestate.to_owned()),
            ]);
            extract_from(&h)
        };
        let long = format!("a={}", "x".repeat(MAX_TRACESTATE_LEN));
        let mut traces = Vec::new();
        collect_all(Sampler::AlwaysOn, || {
            for state in ["vendor=abc", long.as_str()] {
                let s =
                    broker_server_span(&request("process", "call", "o16"), || true, with(state));
                let c = broker_client_span(&request("process", "call", "o16next"), None);
                let mut frame = request_frame();
                set_frame_trace(&mut frame, &c);
                traces.push(sent(&frame).trace);
                drop(c);
                drop(s);
            }

            // 応答には書かない。届いた応答に付いていても読まない
            let c = broker_client_span(&request("process", "call", "o16"), None);
            let mut response = OutgoingFrame::response(1, &CapsulePtr::new()).unwrap();
            set_frame_trace(&mut response, &c);
            assert_eq!(response.header().trace, None);
            let mut h = sent(&request_frame());
            h.kind = FrameKind::Response;
            h.trace = Some(FrameTrace {
                traceparent: tp.to_owned(),
                tracestate: None,
            });
            assert!(remote_trace_context(&h).is_empty_for_test());

            // 無い・壊れているときは空 (新しい根)
            let mut h = sent(&request_frame());
            assert!(remote_trace_context(&h).is_empty_for_test());
            h.trace = Some(FrameTrace {
                traceparent: "00-zzz-yyy-01".to_owned(),
                tracestate: None,
            });
            assert!(remote_trace_context(&h).is_empty_for_test());
            h.trace = Some(FrameTrace {
                traceparent: tp.to_owned(),
                tracestate: Some("k=v".to_owned()),
            });
            assert!(!remote_trace_context(&h).is_empty_for_test());
        });
        assert_eq!(
            traces[0].as_ref().unwrap().tracestate.as_deref(),
            Some("vendor=abc")
        );
        // 上限を超えた tracestate は落とす。traceparent は送る
        let t = traces[1].as_ref().unwrap();
        assert_eq!(t.tracestate, None);
        assert!(t
            .traceparent
            .starts_with("00-4bf92f3577b34da6a3ce929d0e0e4736-"));

        // provider を置いていなければ書かない
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let none = broker_client_span(&request("process", "call", "o16"), None);
        let mut frame = request_frame();
        set_frame_trace(&mut frame, &none);
        assert_eq!(sent(&frame).trace, None);
    }

    // ---- Step 5 (#715): メトリクス (§8) と EC の周期の span (§6.5) ----

    use crate::brokers::frame::{read_frame_measured, write_frame_measured};
    use crate::ExecutionContextCore;
    use opentelemetry::KeyValue;
    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData, ResourceMetrics};
    use opentelemetry_sdk::metrics::exporter::PushMetricExporter;
    use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider, Temporality};
    use opentelemetry_sdk::trace::SimpleSpanProcessor;
    use std::time::{Duration, Instant};

    /// 集めたメトリクスの 1 点
    #[derive(Debug, Clone)]
    struct Point {
        name: String,
        unit: String,
        kind: &'static str,
        attributes: HashMap<String, String>,
        /// histogram の回数 (sum・gauge は 1)
        count: u64,
        /// histogram の合計、sum・gauge の値
        value: f64,
        min: f64,
        bounds: Vec<f64>,
    }

    #[derive(Debug, Clone, Default)]
    struct MetricCollector(Arc<Mutex<Vec<Point>>>);

    fn points_of<T: Copy + Into<f64>>(
        name: &str,
        unit: &str,
        data: &MetricData<T>,
        out: &mut Vec<Point>,
    ) {
        let attrs = |it: &mut dyn Iterator<Item = &KeyValue>| {
            it.map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
                .collect::<HashMap<_, _>>()
        };
        match data {
            MetricData::Histogram(h) => {
                for p in h.data_points() {
                    out.push(Point {
                        name: name.to_owned(),
                        unit: unit.to_owned(),
                        kind: "histogram",
                        attributes: attrs(&mut p.attributes()),
                        count: p.count(),
                        value: p.sum().into(),
                        min: p.min().map(Into::into).unwrap_or(f64::NAN),
                        bounds: p.bounds().collect(),
                    })
                }
            }
            MetricData::Sum(sm) => {
                for p in sm.data_points() {
                    out.push(Point {
                        name: name.to_owned(),
                        unit: unit.to_owned(),
                        kind: "sum",
                        attributes: attrs(&mut p.attributes()),
                        count: 1,
                        value: p.value().into(),
                        min: f64::NAN,
                        bounds: Vec::new(),
                    })
                }
            }
            MetricData::Gauge(g) => {
                for p in g.data_points() {
                    out.push(Point {
                        name: name.to_owned(),
                        unit: unit.to_owned(),
                        kind: "gauge",
                        attributes: attrs(&mut p.attributes()),
                        count: 1,
                        value: p.value().into(),
                        min: f64::NAN,
                        bounds: Vec::new(),
                    })
                }
            }
            MetricData::ExponentialHistogram(_) => {}
        }
    }

    impl PushMetricExporter for MetricCollector {
        async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
            // 累積なので、最後に送られたものだけを残す
            let mut out = Vec::new();
            for sm in metrics.scope_metrics() {
                for m in sm.metrics() {
                    match m.data() {
                        AggregatedMetrics::F64(d) => points_of(m.name(), m.unit(), d, &mut out),
                        AggregatedMetrics::U64(d) => return_u64(m.name(), m.unit(), d, &mut out),
                        AggregatedMetrics::I64(_) => {}
                    }
                }
            }
            *self.0.lock().unwrap() = out;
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

    /// u64 の計器の点 (f64 にして持つ)
    fn return_u64(name: &str, unit: &str, data: &MetricData<u64>, out: &mut Vec<Point>) {
        let attrs = |it: &mut dyn Iterator<Item = &KeyValue>| {
            it.map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
                .collect::<HashMap<_, _>>()
        };
        match data {
            MetricData::Histogram(h) => {
                for p in h.data_points() {
                    out.push(Point {
                        name: name.to_owned(),
                        unit: unit.to_owned(),
                        kind: "histogram",
                        attributes: attrs(&mut p.attributes()),
                        count: p.count(),
                        value: p.sum() as f64,
                        min: p.min().map(|v| v as f64).unwrap_or(f64::NAN),
                        bounds: p.bounds().collect(),
                    })
                }
            }
            MetricData::Sum(sm) => {
                for p in sm.data_points() {
                    out.push(Point {
                        name: name.to_owned(),
                        unit: unit.to_owned(),
                        kind: "sum",
                        attributes: attrs(&mut p.attributes()),
                        count: 1,
                        value: p.value() as f64,
                        min: f64::NAN,
                        bounds: Vec::new(),
                    })
                }
            }
            _ => {}
        }
    }

    /// メトリクスの provider を置いて f を動かし、集めた点を返す (トレースの provider は置かない)
    fn metrics_of(f: impl FnOnce()) -> Vec<Point> {
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        metrics_with(f)
    }

    /// SERIAL を持ったまま呼ぶ
    fn metrics_with(f: impl FnOnce()) -> Vec<Point> {
        let c = MetricCollector::default();
        let provider = SdkMeterProvider::builder()
            .with_reader(
                PeriodicReader::builder(c.clone())
                    .with_interval(Duration::from_secs(3600))
                    .build(),
            )
            .build();
        install_meter_provider(provider.clone());
        f();
        uninstall_meter_provider();
        provider.force_flush().unwrap();
        let _ = provider.shutdown();
        let points = c.0.lock().unwrap().clone();
        points
    }

    fn points<'a>(ps: &'a [Point], name: &str, key: &str, value: &str) -> Vec<&'a Point> {
        ps.iter()
            .filter(|p| p.name == name && p.attributes.get(key).map(String::as_str) == Some(value))
            .collect()
    }

    fn single<'a>(ps: &'a [Point], name: &str, key: &str, value: &str) -> &'a Point {
        let v = points(ps, name, key, value);
        assert_eq!(v.len(), 1, "{name} {key}={value}: {ps:#?}");
        v[0]
    }

    #[test]
    fn process_duration_is_recorded_once_per_entry() {
        let p = new_inc("o5dur0");
        let id = p.identifier().to_string();
        let ps = metrics_of(|| {
            p.lock().unwrap().call(one_arg()).unwrap();
            // execute → invoke → call は外側の 1 回だけ数える (§6.2 と同じ)
            p.lock().unwrap().execute().unwrap();
            p.lock().unwrap().execute().unwrap();
            // EC の下でも、トレースの provider が無くても取る (§6.5 の off)
            let _ec = ec_scope();
            p.lock().unwrap().call(one_arg()).unwrap();
        });
        let mine = points(&ps, "juiz.process.duration", "juiz.process.id", &id);
        assert_eq!(mine.len(), 2, "{mine:#?}");
        let call = mine
            .iter()
            .find(|p| p.attributes["juiz.process.operation"] == "call")
            .unwrap();
        assert_eq!(call.count, 2);
        assert_eq!(call.unit, "s");
        assert_eq!(call.kind, "histogram");
        assert_eq!(call.bounds, super::super::DURATION_BOUNDARIES.to_vec());
        assert!(!call.attributes.contains_key("error.type"));
        let execute = mine
            .iter()
            .find(|p| p.attributes["juiz.process.operation"] == "execute")
            .unwrap();
        assert_eq!(execute.count, 2);
    }

    fn one_arg() -> CapsuleMap {
        one()
    }

    #[test]
    fn process_duration_has_error_type_on_failure() {
        fn fail(_: CapsuleMap) -> JuizResult<Capsule> {
            Err(anyhow::Error::from(JuizError::InvalidValueError {
                message: "bad".to_owned(),
            }))
        }
        let m = ProcessManifest::new("otel_fail").name("o5fail0");
        let p = ProcessPtr::new(process_new(m, fail).unwrap());
        let id = p.identifier().to_string();
        let ps = metrics_of(|| {
            let _ = p.lock().unwrap().call(CapsuleMap::new());
        });
        let pt = single(&ps, "juiz.process.duration", "juiz.process.id", &id);
        assert_eq!(pt.attributes["error.type"], "InvalidValueError");
    }

    #[test]
    fn no_metrics_without_provider() {
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        assert!(!super::super::metrics::metering());
        let p = new_inc("o5none0");
        let span = process_span(
            &ProcessSpanInfo::new(&ProcessManifest::new("x").name("x"), &p.identifier()),
            ProcessOperation::Call,
        );
        assert!(span.is_none_for_test());
        assert!(!span.has_metric_for_test());
    }

    /// EC の core を作り、Process を 1 つ結び付ける
    fn ec_core(name: &str, p: &ProcessPtr) -> Arc<Mutex<ExecutionContextCore>> {
        let core = ExecutionContextCore::new();
        {
            let mut c = core.lock().unwrap();
            c.set_cycle_observer(ec_cycle_observer(
                &format!("core://core/ExecutionContext/{name}::TimerEC"),
                "TimerEC",
                name,
            ));
            c.bind(p.clone()).unwrap();
        }
        core
    }

    #[test]
    fn ec_metrics_period_lateness_and_overrun() {
        let p = new_inc("o5ec0p");
        let core = ec_core("o5ec0", &p);
        let ec_id = "core://core/ExecutionContext/o5ec0::TimerEC";
        let ps = metrics_of(|| {
            let c = core.lock().unwrap();
            // 予定どおりに始まり、周期 (10 秒) に収まる回
            c.svc_scheduled(Instant::now(), Duration::from_secs(10))
                .unwrap();
            std::thread::sleep(Duration::from_millis(2));
            // 予定より 20ms 遅れて始まり、周期 (1ms) を超えた回
            c.svc_scheduled(
                Instant::now() - Duration::from_millis(20),
                Duration::from_millis(1),
            )
            .unwrap();
            // 予定を持たない EC (main_loop_ec など) の回
            c.svc().unwrap();
        });
        let period = single(&ps, "juiz.ec.period", "juiz.ec.id", ec_id);
        // 周期は前の回の開始から。3 回なので 2 つ
        assert_eq!(period.count, 2);
        // 1 回目と 2 回目の間は 2ms 以上空けた
        assert!(period.value >= 0.002, "{period:?}");
        assert_eq!(
            single(&ps, "juiz.ec.execution.duration", "juiz.ec.id", ec_id).count,
            3
        );
        let lateness = single(&ps, "juiz.ec.lateness", "juiz.ec.id", ec_id);
        assert_eq!(lateness.count, 2);
        assert!(lateness.value >= 0.020, "{lateness:?}");
        let overrun = single(&ps, "juiz.ec.overrun", "juiz.ec.id", ec_id);
        assert_eq!(
            (overrun.kind, overrun.value, overrun.unit.as_str()),
            ("sum", 1.0, "{cycle}")
        );
        let rate = single(&ps, "juiz.ec.rate.target", "juiz.ec.id", ec_id);
        assert_eq!(
            (rate.kind, rate.value, rate.unit.as_str()),
            ("gauge", 1000.0, "Hz")
        );
        // EC の Process の時間も取る
        assert_eq!(
            single(
                &ps,
                "juiz.process.duration",
                "juiz.process.id",
                &p.identifier().to_string()
            )
            .count,
            3
        );
    }

    #[test]
    fn ec_holder_with_timer_ec_records_metrics() {
        use crate::ecs::execution_context_function::ExecutionContextFunction;
        use crate::ecs::execution_context_holder::ExecutionContextHolder;
        use crate::ecs::timer_ec::TimerEC;
        let p = new_inc("o5holder0p");
        let holder = ExecutionContextHolder::new(
            "TimerEC",
            TimerEC::new("o5holder0", 1000.0).unwrap(),
            false,
            "",
        )
        .unwrap();
        let ec_id = holder.lock().unwrap().identifier().clone();
        holder.lock().unwrap().bind(p.clone()).unwrap();
        let ps = metrics_of(|| {
            holder.lock().unwrap().start().unwrap();
            std::thread::sleep(Duration::from_millis(100));
            holder.lock().unwrap().stop().unwrap();
        });
        // 1 kHz で 100ms なので、周期は数十回は取れている
        let period = single(&ps, "juiz.ec.period", "juiz.ec.id", &ec_id);
        assert!(period.count >= 20, "{period:?}");
        assert_eq!(
            single(&ps, "juiz.ec.rate.target", "juiz.ec.id", &ec_id).value,
            1000.0
        );
        assert!(single(&ps, "juiz.ec.lateness", "juiz.ec.id", &ec_id).count >= 20);
    }

    /// EC の周期の span を集める。`ec_spans` を決め、juiz の sampler と箱を挟んだ provider で
    fn ec_spans_of(mode: EcSpans, ratio: f64, f: impl FnOnce()) -> Vec<SpanData> {
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let c = Collector::default();
        let provider = SdkTracerProvider::builder()
            .with_sampler(JuizSampler::new(Sampler::ParentBased(Box::new(
                Sampler::TraceIdRatioBased(ratio),
            ))))
            .with_span_processor(EcSpanProcessor::new(SimpleSpanProcessor::new(c.clone())))
            .build();
        set_ec_spans(mode);
        install_tracer_provider(provider.clone());
        f();
        uninstall_tracer_provider();
        set_ec_spans(EcSpans::Overrun);
        let _ = provider.shutdown();
        let spans = c.0.lock().unwrap().clone();
        spans
    }

    /// 周期に収まる回と、超えた回を 1 回ずつ
    fn two_cycles(core: &Arc<Mutex<ExecutionContextCore>>) {
        // holder の周期のスレッドと同じく、EC の印を持って動かす
        let _ec = ec_scope();
        let c = core.lock().unwrap();
        c.svc_scheduled(Instant::now(), Duration::from_secs(10))
            .unwrap();
        c.svc_scheduled(
            Instant::now() - Duration::from_millis(5),
            Duration::from_millis(1),
        )
        .unwrap();
    }

    #[test]
    fn ec_spans_all_makes_a_root_per_cycle() {
        let p = new_inc("o5all0p");
        let core = ec_core("o5all0", &p);
        let spans = ec_spans_of(EcSpans::All, 1.0, || two_cycles(&core));
        let roots: Vec<&SpanData> = spans
            .iter()
            .filter(|s| s.name == "ec.cycle o5all0")
            .collect();
        assert_eq!(roots.len(), 2, "{:?}", names_of(&spans));
        for r in roots.iter() {
            assert_eq!(r.parent_span_id, SpanId::INVALID);
            assert_eq!(
                attr(r, "juiz.ec.id").unwrap().as_str(),
                "core://core/ExecutionContext/o5all0::TimerEC"
            );
            assert_eq!(attr(r, "juiz.ec.type_name").unwrap().as_str(), "TimerEC");
            assert_eq!(attr(r, "juiz.ec.rate.target").is_some(), true);
            assert!(attr(r, "juiz.ec.lateness").is_some());
        }
        let overrun: Vec<bool> = roots
            .iter()
            .map(|r| attr(r, "juiz.ec.overrun") == Some(&opentelemetry::Value::Bool(true)))
            .collect();
        assert_eq!(overrun, vec![false, true]);
        // EC が動かす Process の span は周期の span の子
        let execs: Vec<&SpanData> = spans
            .iter()
            .filter(|s| s.name == "process.execute o5all0p")
            .collect();
        assert_eq!(execs.len(), 2);
        is_child(execs[0], roots[0]);
        is_child(execs[1], roots[1]);
    }

    #[test]
    fn ec_spans_overrun_sends_only_overrun_cycles() {
        let p = new_inc("o5ovr0p");
        let core = ec_core("o5ovr0", &p);
        // sample_ratio 0 でも、超えた回は送る (§6.5)
        let spans = ec_spans_of(EcSpans::Overrun, 0.0, || two_cycles(&core));
        let mine: Vec<&SpanData> = spans.iter().filter(|s| s.name.contains("o5ovr0")).collect();
        assert_eq!(mine.len(), 2, "{:?}", names_of(&spans));
        let root = find(&spans, "ec.cycle o5ovr0");
        assert_eq!(
            attr(root, "juiz.ec.overrun"),
            Some(&opentelemetry::Value::Bool(true))
        );
        assert!(attr(root, "juiz.ec.dropped_spans").is_none());
        is_child(find(&spans, "process.execute o5ovr0p"), root);
    }

    #[test]
    fn ec_spans_overrun_drops_spans_over_the_limit() {
        static CHILD: std::sync::OnceLock<ProcessPtr> = std::sync::OnceLock::new();
        fn many(_: CapsuleMap) -> JuizResult<Capsule> {
            let c = CHILD.get().unwrap();
            for _ in 0..1100 {
                c.lock().unwrap().call(one()).unwrap();
            }
            Ok(jvalue!(0).into())
        }
        let _ = CHILD.set(new_inc("o5many0c"));
        let m = ProcessManifest::new("otel_many").name("o5many0p");
        let p = ProcessPtr::new(process_new(m, many).unwrap());
        let core = ec_core("o5many0", &p);
        let spans = ec_spans_of(EcSpans::Overrun, 1.0, || {
            let _ec = ec_scope();
            let c = core.lock().unwrap();
            c.svc_scheduled(
                Instant::now() - Duration::from_millis(5),
                Duration::from_millis(1),
            )
            .unwrap();
        });
        let root = find(&spans, "ec.cycle o5many0");
        // 1100 回の call + 1 回の execute のうち、1024 個まで溜める
        let calls = spans
            .iter()
            .filter(|s| s.name == "process.call o5many0c")
            .count();
        let exec = spans
            .iter()
            .filter(|s| s.name == "process.execute o5many0p")
            .count();
        assert_eq!(calls + exec, 1024);
        assert_eq!(
            attr(root, "juiz.ec.dropped_spans"),
            Some(&opentelemetry::Value::I64(1101 - 1024))
        );
    }

    #[test]
    fn ec_spans_off_makes_no_span() {
        let p = new_inc("o5off0p");
        let core = ec_core("o5off0", &p);
        let spans = ec_spans_of(EcSpans::Off, 1.0, || {
            // EC の印が無くても、周期の中では span を作らない
            let c = core.lock().unwrap();
            c.svc_scheduled(
                Instant::now() - Duration::from_millis(5),
                Duration::from_millis(1),
            )
            .unwrap();
        });
        assert!(
            !spans.iter().any(|s| s.name.contains("o5off0")),
            "{:?}",
            names_of(&spans)
        );
    }

    #[test]
    fn remote_call_in_overrun_cycle_is_not_sampled() {
        static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        fn calls_remote(_: CapsuleMap) -> JuizResult<Capsule> {
            let span = broker_client_span(&request("process", "call", "o5remote"), None);
            span.inject(|k, v| {
                if k == "traceparent" {
                    SEEN.lock().unwrap().push(v)
                }
            });
            Ok(jvalue!(0).into())
        }
        let m = ProcessManifest::new("otel_remote").name("o5rem0p");
        let p = ProcessPtr::new(process_new(m, calls_remote).unwrap());
        let core = ec_core("o5rem0", &p);
        let _ = ec_spans_of(EcSpans::Overrun, 1.0, || two_cycles(&core));
        let seen = SEEN.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        // 超えたかは呼んだ先ではわからないので、サンプルしない印で送る
        assert!(seen.iter().all(|t| t.ends_with("-00")), "{seen:?}");
        // all のときは sample_ratio に従う
        SEEN.lock().unwrap().clear();
        let _ = ec_spans_of(EcSpans::All, 1.0, || two_cycles(&core));
        let seen = SEEN.lock().unwrap().clone();
        assert!(seen.iter().all(|t| t.ends_with("-01")), "{seen:?}");
    }

    #[test]
    fn broker_metrics_have_method_side_and_error() {
        let ps = metrics_of(|| {
            let ok = broker_client_span(&request("process", "o5ok", "o5b0"), Some(("h", 1)));
            ok.record(&Ok::<(), anyhow::Error>(()));
            drop(ok);
            let ng = broker_client_span(&request("process", "o5fail", "o5b1"), None);
            ng.record(&Err::<(), _>(anyhow::Error::from(
                JuizError::InvalidValueError {
                    message: "x".to_owned(),
                },
            )));
            drop(ng);
            let server = broker_server_span(
                &request("process", "o5unknown", "o5b2"),
                || false,
                TraceContext::default(),
            );
            drop(server);
        });
        let client = single(
            &ps,
            "juiz.broker.request.duration",
            "rpc.method",
            "process/o5ok",
        );
        assert_eq!(client.attributes["juiz.broker.side"], "client");
        assert_eq!(client.attributes["juiz.broker.type"], "http");
        assert!(!client.attributes.contains_key("juiz.target.id"));
        let failed = single(
            &ps,
            "juiz.broker.request.duration",
            "rpc.method",
            "process/o5fail",
        );
        assert_eq!(failed.attributes["error.type"], "InvalidValueError");
        // 受ける側の知らない名前は _OTHER (span と同じ)
        let server = single(&ps, "juiz.broker.request.duration", "rpc.method", "_OTHER");
        assert_eq!(server.attributes["juiz.broker.side"], "server");
    }

    #[test]
    fn frame_size_is_measured_on_both_sides() {
        let mut buf = Vec::new();
        let ps = metrics_of(|| {
            let frame = request_frame();
            write_frame_measured(&frame, &mut buf, "o5frame", BrokerSide::Client).unwrap();
            read_frame_measured(
                &mut buf.as_slice(),
                &Default::default(),
                "o5frame",
                BrokerSide::Server,
            )
            .unwrap();
            frame_size("o5frame", BrokerSide::Server, FrameDirection::Response, 100);
            shm_bytes("o5frame", 4096);
            shm_bytes("o5frame", 4096);
        });
        let sizes = points(&ps, "juiz.broker.frame.size", "juiz.broker.type", "o5frame");
        assert_eq!(sizes.len(), 3, "{sizes:#?}");
        let get = |side: &str, kind: &str| {
            sizes
                .iter()
                .find(|p| {
                    p.attributes["juiz.broker.side"] == side
                        && p.attributes["juiz.frame.kind"] == kind
                })
                .unwrap()
        };
        assert_eq!(get("client", "request").value, buf.len() as f64);
        assert_eq!(get("server", "request").value, buf.len() as f64);
        assert_eq!(get("server", "response").value, 100.0);
        assert_eq!(get("client", "request").unit, "By");
        assert_eq!(
            get("client", "request").bounds,
            super::super::SIZE_BOUNDARIES.to_vec()
        );
        let shm = single(&ps, "juiz.broker.shm.bytes", "juiz.broker.type", "o5frame");
        assert_eq!(shm.value, 8192.0);
    }

    #[test]
    fn topic_publish_and_push_failures_are_counted() {
        let topic = TopicPtr::new("o5ns/topic", uuid::Uuid::new_v4());
        let tp = topic.process_ptr();
        let p = new_inc("o5tpub");
        let s1 = new_inc("o5tsub");
        link(&p, &tp, "input", ConnectionType::Push);
        link(&tp, &s1, "v", ConnectionType::Push);
        let ps = metrics_of(|| {
            p.lock().unwrap().execute().unwrap();
            // ほかの System から届いた値は publish に数えない
            topic
                .push(jvalue!(3).into(), Some(uuid::Uuid::new_v4()))
                .unwrap();
            topic_event(TopicEvent::PushFailed, "o5ns/topic", &"sub-a");
            topic_event(TopicEvent::PushFailed, "o5ns/topic", &"sub-a");
            topic_event(TopicEvent::SubscriberDropped, "o5ns/topic", &"sub-a");
        });
        let publish = single(
            &ps,
            "juiz.topic.publish",
            "messaging.destination.name",
            "o5ns/topic",
        );
        assert_eq!((publish.value, publish.unit.as_str()), (1.0, "{message}"));
        let failures = single(
            &ps,
            "juiz.topic.push.failures",
            "messaging.destination.name",
            "o5ns/topic",
        );
        assert_eq!(failures.value, 2.0);
        assert_eq!(failures.attributes["juiz.topic.subscriber.id"], "sub-a");
        let dropped = single(
            &ps,
            "juiz.topic.subscriber.dropped",
            "messaging.destination.name",
            "o5ns/topic",
        );
        assert_eq!(dropped.value, 1.0);
        // Topic の Process 自体の時間は数えない。受け手は 2 回 (publish と届いた値)
        assert!(points(
            &ps,
            "juiz.process.duration",
            "juiz.process.id",
            &tp.identifier().to_string()
        )
        .is_empty());
        assert_eq!(
            single(
                &ps,
                "juiz.process.duration",
                "juiz.process.id",
                &s1.identifier().to_string()
            )
            .count,
            2
        );
    }

    #[test]
    fn metrics_and_traces_work_together() {
        let p = new_inc("o5both0");
        let id = p.identifier().to_string();
        let mut spans = Vec::new();
        let ps = {
            let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
            let c = Collector::default();
            let provider = SdkTracerProvider::builder()
                .with_simple_exporter(c.clone())
                .build();
            install_tracer_provider(provider.clone());
            let ps = metrics_with(|| {
                p.lock().unwrap().call(one()).unwrap();
            });
            uninstall_tracer_provider();
            let _ = provider.shutdown();
            spans.extend(c.0.lock().unwrap().iter().cloned());
            ps
        };
        assert_eq!(
            single(&ps, "juiz.process.duration", "juiz.process.id", &id).count,
            1
        );
        assert!(spans.iter().any(|s| s.name == "process.call o5both0"));
    }

    // ---- ログ (§9、Step 6 #716) ----

    /// in-memory のログの exporter。本文・target・trace_id・span_id を溜める
    #[derive(Debug, Clone, Default)]
    struct LogCollector(Arc<Mutex<Vec<LogSeen>>>);

    #[derive(Debug, Clone)]
    struct LogSeen {
        body: String,
        target: String,
        severity: Option<opentelemetry::logs::Severity>,
        trace: Option<(opentelemetry::trace::TraceId, SpanId)>,
    }

    impl opentelemetry_sdk::logs::LogExporter for LogCollector {
        async fn export(&self, batch: opentelemetry_sdk::logs::LogBatch<'_>) -> OTelSdkResult {
            let mut v = self.0.lock().unwrap();
            for (r, _) in batch.iter() {
                v.push(LogSeen {
                    body: match r.body() {
                        Some(opentelemetry::logs::AnyValue::String(s)) => s.to_string(),
                        other => format!("{other:?}"),
                    },
                    target: r.target().map(|t| t.to_string()).unwrap_or_default(),
                    severity: r.severity_number(),
                    trace: r.trace_context().map(|t| (t.trace_id, t.span_id)),
                });
            }
            Ok(())
        }
    }

    /// env_logger の段階を `level` にした JuizLogger
    fn juiz_logger(level: log::LevelFilter) -> JuizLogger {
        JuizLogger::new(
            crate::env_logger::Builder::new()
                .filter_level(level)
                .is_test(true)
                .build(),
        )
    }

    fn emit(logger: &JuizLogger, target: &str, level: log::Level, msg: &str) {
        log::Log::log(
            logger,
            &log::Record::builder()
                .target(target)
                .level(level)
                .args(format_args!("{msg}"))
                .build(),
        );
    }

    /// ログの provider を置いて f を動かし、OTel に流れたログを返す
    fn collect_logs(f: impl FnOnce()) -> Vec<LogSeen> {
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let c = LogCollector::default();
        let provider = opentelemetry_sdk::logs::SdkLoggerProvider::builder()
            .with_simple_exporter(c.clone())
            .build();
        install_logger_provider(&provider);
        f();
        uninstall_logger_provider();
        let _ = provider.shutdown();
        let logs = c.0.lock().unwrap().clone();
        logs
    }

    #[test]
    fn log_in_a_process_span_has_its_trace_id_and_span_id() {
        let logger = juiz_logger(log::LevelFilter::Info);
        let p = new_inc("o6log0");
        let mut spans = Vec::new();
        let logs = collect_logs(|| {
            let c = Collector::default();
            let provider = SdkTracerProvider::builder()
                .with_simple_exporter(c.clone())
                .build();
            install_tracer_provider(provider.clone());
            {
                let info = ProcessSpanInfo::new(
                    &ProcessManifest::new("otel_inc").name("o6log0"),
                    &p.identifier(),
                );
                let _span = process_span(&info, ProcessOperation::Call);
                emit(&logger, "o6log_test", log::Level::Info, "inside");
            }
            emit(&logger, "o6log_test", log::Level::Info, "outside");
            uninstall_tracer_provider();
            let _ = provider.shutdown();
            spans.extend(c.0.lock().unwrap().iter().cloned());
        });
        let span = spans
            .iter()
            .find(|s| s.name == "process.call o6log0")
            .expect("process span");
        let inside = logs.iter().find(|l| l.body == "inside").expect("inside");
        assert_eq!(
            inside.trace,
            Some((span.span_context.trace_id(), span.span_context.span_id()))
        );
        assert_eq!(inside.target, "o6log_test");
        assert_eq!(inside.severity, Some(opentelemetry::logs::Severity::Info));
        // span の外のログには付けない
        let outside = logs.iter().find(|l| l.body == "outside").expect("outside");
        assert_eq!(outside.trace, None);
    }

    #[test]
    fn log_follows_the_level_of_env_logger() {
        // OTel に流す段階は env_logger (RUST_LOG) と同じ (§9)
        let logger = juiz_logger(log::LevelFilter::Warn);
        let logs = collect_logs(|| {
            emit(&logger, "o6level_test", log::Level::Warn, "warn");
            emit(&logger, "o6level_test", log::Level::Info, "info");
            emit(&logger, "o6level_test", log::Level::Debug, "debug");
        });
        let bodies: Vec<&str> = logs.iter().map(|l| l.body.as_str()).collect();
        assert_eq!(bodies, ["warn"]);
    }

    #[test]
    fn logs_of_opentelemetry_itself_are_not_forwarded() {
        // OTel の SDK・exporter・juiz の telemetry のログは流さない (§9)
        let logger = juiz_logger(log::LevelFilter::Trace);
        let logs = collect_logs(|| {
            for t in [
                "opentelemetry_sdk::logs",
                "opentelemetry_otlp",
                "juiz_core::telemetry::otel",
                "tonic::transport",
                "h2::codec",
                "hyper_util::client",
                "o6excl_test",
            ] {
                emit(&logger, t, log::Level::Warn, t);
            }
        });
        let bodies: Vec<&str> = logs.iter().map(|l| l.body.as_str()).collect();
        assert_eq!(bodies, ["o6excl_test"]);
        assert!(!super::super::logs::is_excluded("h2o"));
        assert!(!super::super::logs::is_excluded("juiz_core::processes"));
    }

    #[test]
    fn no_logs_are_forwarded_without_the_provider() {
        let logger = juiz_logger(log::LevelFilter::Info);
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        assert!(!logging_on());
        // 橋が無ければ env_logger にだけ書く (落ちない)
        emit(&logger, "o6none_test", log::Level::Info, "x");
    }

    #[test]
    fn logs_option_decides_whether_the_bridge_is_installed() {
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let conf = |logs: bool| {
            jvalue!({"option": {"telemetry": {
                "enable": true, "traces": false, "metrics": false, "logs": logs,
                "endpoint": "http://127.0.0.1:9"
            }}})
        };
        // logs: false (既定) なら橋を付けない
        let s = init(&conf(false), "u6").unwrap().unwrap();
        assert!(s.enable && !s.logs);
        assert!(!logging_on());
        shutdown();
        // logs: true なら付け、shutdown で外す
        let s = init(&conf(true), "u6").unwrap().unwrap();
        assert!(s.logs);
        assert!(logging_on());
        shutdown();
        assert!(!logging_on());
    }
}
