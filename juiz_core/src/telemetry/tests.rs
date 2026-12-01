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
                let s = broker_server_span(&request("process", "call", "o15target"), || true, remote);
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
        let client = broker.iter().find(|s| s.span_kind == SpanKind::Client).unwrap();
        let server = broker.iter().find(|s| s.span_kind == SpanKind::Server).unwrap();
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
                let s = broker_server_span(&request("process", "call", "o16"), || true, with(state));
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
        assert_eq!(traces[0].as_ref().unwrap().tracestate.as_deref(), Some("vendor=abc"));
        // 上限を超えた tracestate は落とす。traceparent は送る
        let t = traces[1].as_ref().unwrap();
        assert_eq!(t.tracestate, None);
        assert!(t.traceparent.starts_with("00-4bf92f3577b34da6a3ce929d0e0e4736-"));

        // provider を置いていなければ書かない
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let none = broker_client_span(&request("process", "call", "o16"), None);
        let mut frame = request_frame();
        set_frame_trace(&mut frame, &none);
        assert_eq!(sent(&frame).trace, None);
    }
}
