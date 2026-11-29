//! Topic の口 (§16) のグルーとホストの道具の確かめ。メモリの中で、出した値を取り込みとして返す
//! 試験用のブローカー (memtopic) を define_broker_entry! で作り、ホストの道具から読む (§16.7)

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::host::{BrokerEntry, EchoHandler};
use super::*;
use crate::prelude::*;

struct MemTopicBroker;

/// 出した値 (本体なら説明付き、§16.11)
type Routed = (Option<crate::frame::BodyDesc>, Vec<u8>);
/// 出した値の行き先 (取り込みのスレッドへの送り口)。Topic の名前 → 送り口
type Routes = Arc<Mutex<HashMap<String, mpsc::Sender<Routed>>>>;

struct MemTopicServer {
    /// 出した値をどの Topic の取り込みに返すか (from → to)
    loopback: (String, String),
    schema: Option<Value>,
    routes: Routes,
}

struct NoClient;
impl ClientHandle for NoClient {
    fn request(&self, _request: FrameSource<'_>, _response: FrameReceiver<'_>) -> Result<(), BrokerError> {
        Err(BrokerError::unavailable("no client"))
    }
}

impl BrokerPlugin for MemTopicBroker {
    const TYPE_NAME: &'static str = "memtopic";
    type Server = MemTopicServer;
    type Client = NoClient;

    fn start(manifest: Value, host: ServerHost) -> Result<(MemTopicServer, String), BrokerError> {
        let lb = &manifest["topic_loopback"];
        let s = |k: &str| lb[k].as_str().unwrap_or_default().to_owned();
        // ホストは manifest に system_uuid を足す (§16.2)。ここでは渡されたことだけを確かめる
        let mut name = format!("memtopic:{}", manifest["system_uuid"].as_str().unwrap_or("none"));
        // 一覧が変わったことを知らせる口 (§16.10)。知らせられたかを名前に付ける
        if manifest["notify"].as_bool() == Some(true) && host.topic_imports_changed() {
            name.push_str(":notified");
        }
        Ok((
            MemTopicServer { loopback: (s("from"), s("to")), schema: lb.get("schema").cloned(), routes: Arc::default() },
            name,
        ))
    }

    fn connect(_manifest: Value) -> Result<NoClient, BrokerError> {
        Ok(NoClient)
    }
}

struct MemPublisher {
    to: String,
    routes: Routes,
}

impl TopicPublisher for MemPublisher {
    fn write(&self, value: &[u8]) -> Result<(), BrokerError> {
        if value == b"fail" {
            return Err(BrokerError::error("write failed on purpose"));
        }
        if let Some(tx) = self.routes.lock().unwrap().get(&self.to) {
            let _ = tx.send((None, value.to_vec()));
        }
        Ok(())
    }

    fn write_body(&self, desc: &crate::frame::BodyDesc, body: &[u8]) -> Result<(), BrokerError> {
        if let Some(tx) = self.routes.lock().unwrap().get(&self.to) {
            let _ = tx.send((Some(desc.clone()), body.to_vec()));
        }
        Ok(())
    }
}

/// 取り込みのスレッド。落とすと送り口を外し、スレッドが終わるのを待つ (§16.5)
struct MemSubscriber {
    name: String,
    routes: Routes,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TopicSubscriber for MemSubscriber {}

impl Drop for MemSubscriber {
    fn drop(&mut self) {
        self.routes.lock().unwrap().remove(&self.name);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl ServerHandle for MemTopicServer {
    fn stop(self) {}

    const TOPICS: bool = true;
    const TOPIC_BODIES: bool = true;

    fn topic_imports(&self) -> Result<Vec<TopicDecl>, BrokerError> {
        Ok(vec![TopicDecl { name: self.loopback.1.clone(), schema: self.schema.clone() }])
    }

    fn topic_publish(&self, topic: TopicInfo) -> Result<Option<Box<dyn TopicPublisher>>, BrokerError> {
        if topic.name == "panic" {
            panic!("publish panicked");
        }
        if topic.name != self.loopback.0 {
            return Ok(None);
        }
        Ok(Some(Box::new(MemPublisher { to: self.loopback.1.clone(), routes: self.routes.clone() })))
    }

    fn topic_subscribe(&self, topic: TopicInfo, sink: TopicSink) -> Result<Option<Box<dyn TopicSubscriber>>, BrokerError> {
        if topic.name != self.loopback.1 {
            return Ok(None);
        }
        let (tx, rx) = mpsc::channel::<Routed>();
        self.routes.lock().unwrap().insert(topic.name.clone(), tx);
        let thread = std::thread::spawn(move || {
            for (desc, v) in rx {
                let r = match desc {
                    Some(d) => sink.deliver_body(&d, &v),
                    None => sink.deliver(&v),
                };
                if let Err(e) = r {
                    log::debug!("memtopic: deliver failed. {e}");
                }
            }
        });
        Ok(Some(Box::new(MemSubscriber { name: topic.name, routes: self.routes.clone(), thread: Some(thread) })))
    }
}

crate::define_broker_entry!(MemTopicBroker, fn memtopic_entry);

fn entry() -> Arc<BrokerEntry> {
    unsafe { BrokerEntry::load(memtopic_entry, "memtopic (test)", None) }.unwrap()
}

fn info(name: &str, schema: Option<Value>) -> TopicInfo {
    TopicInfo { name: name.to_owned(), namespace: String::new(), short_name: name.to_owned(), schema }
}

#[test]
fn info_has_topic_and_mem_broker_does_not() {
    let e = entry();
    assert_eq!(e.info().topic, Some(TOPIC_PORT_VERSION));
    assert!(e.has_topic_port());
    // 本体を受け取るブローカーは topic_encodings に 2 を書く (§16.11)
    assert_eq!(e.info().topic_encodings, vec![TOPIC_ENCODING_MSGPACK, TOPIC_ENCODING_BODY]);
    // Topic の口を書かないブローカー (tests.rs の mem) は "topic" を書かない
    let mem = unsafe { BrokerEntry::load(super::tests::broker_factory_cabi, "mem (test)", None) }.unwrap();
    assert_eq!(mem.info().topic, None);
    assert_eq!(mem.info().topic_encodings, vec![TOPIC_ENCODING_MSGPACK]);
    assert!(!mem.has_topic_port());
    let server = mem.start_server(&jvalue!({}), Arc::new(EchoHandler::default())).unwrap();
    assert!(!server.has_topic_port());
    assert!(server.topic_imports().is_err());
}

#[test]
fn publish_write_and_deliver() {
    let e = entry();
    let schema = jvalue!({ "name": "test.Num", "fingerprint": "sha256:00", "avro": { "type": "record" } });
    let server = e
        .start_server(
            &jvalue!({ "topic_loopback": { "from": "out", "to": "in", "schema": schema }, "system_uuid": "u1" }),
            Arc::new(EchoHandler::default()),
        )
        .unwrap();
    assert_eq!(server.name(), "memtopic:u1");
    assert!(server.has_topic_port());

    let imports = server.topic_imports().unwrap();
    assert_eq!(imports, vec![TopicDecl { name: "in".to_owned(), schema: Some(schema.clone()) }]);

    assert!(server.topic_accepts_bodies());
    let (tx, rx) = mpsc::channel::<(u32, Vec<u8>, Vec<u8>)>();
    let tx = Mutex::new(tx);
    let sub = server
        .topic_subscribe(
            &info("in", Some(schema.clone())),
            Arc::new(move |encoding, v: &[u8], desc: &[u8]| {
                if v == b"refuse" {
                    return JUIZ_BROKER_HOST_REFUSED;
                }
                if v == b"panic" {
                    panic!("deliver panicked");
                }
                tx.lock().unwrap().send((encoding, v.to_vec(), desc.to_vec())).unwrap();
                JUIZ_OK
            }),
        )
        .unwrap()
        .expect("memtopic subscribes 'in'");
    // 出さない Topic は None
    assert!(server.topic_publish(&info("other", None)).unwrap().is_none());
    assert!(server.topic_subscribe(&info("other", None), Arc::new(|_, _, _| JUIZ_OK)).unwrap().is_none());

    let publisher = server.topic_publish(&info("out", None)).unwrap().expect("memtopic publishes 'out'");
    publisher.write(TOPIC_ENCODING_MSGPACK, b"\x01").unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), (TOPIC_ENCODING_MSGPACK, b"\x01".to_vec(), vec![]));
    // 断った値・panic した値の後も届く
    publisher.write(TOPIC_ENCODING_MSGPACK, b"refuse").unwrap();
    publisher.write(TOPIC_ENCODING_MSGPACK, b"panic").unwrap();
    publisher.write(TOPIC_ENCODING_MSGPACK, b"\x02").unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap().1, b"\x02".to_vec());

    // 本体 (§16.11): 説明と生バイトがそのまま往復する
    let desc = br#"{"kind":"image","width":2,"height":1,"format":"l8","stride":2}"#;
    publisher.write_body(desc, &[7, 9]).unwrap();
    let (enc, body, got) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((enc, body), (TOPIC_ENCODING_BODY, vec![7, 9]));
    let got: crate::frame::BodyDesc = serde_json::from_slice(&got).unwrap();
    assert_eq!(got, serde_json::from_slice(desc).unwrap());
    // 読めない説明はグルーが断る
    let f = publisher.write_body(b"{", &[1]).unwrap_err();
    assert!(f.message.contains("body description"), "{f}");

    // プラグインの失敗はコードと文になる
    let f = publisher.write(TOPIC_ENCODING_MSGPACK, b"fail").unwrap_err();
    assert_eq!(f.code, JUIZ_BROKER_ERROR);
    assert!(f.message.contains("write failed on purpose"), "{f}");
    // 知らない encoding はグルーが断る
    let f = publisher.write(9, b"\x01").unwrap_err();
    assert!(f.message.contains("encoding 9"), "{f}");
    // panic は境界を越えずにコードになる
    let e = server.topic_publish(&info("panic", None)).err().expect("publish panicked");
    assert!(format!("{e:#}").contains("publish panicked"), "{e:#}");

    // 閉じたら書けない。2 回閉じてもよい
    publisher.close();
    publisher.close();
    assert!(publisher.is_closed());
    assert!(publisher.write(TOPIC_ENCODING_MSGPACK, b"\x03").is_err());

    // サーバーを止めると、残っている取り込みも閉じる
    drop(server);
    assert!(sub.is_closed());
}

#[test]
fn topic_port_is_checked_on_load() {
    extern "C" fn topic_info(out: *const JuizBytesSink) -> i64 {
        let b = br#"{"type_name":"bad","abi_version":1,"plugin_name":"bad","plugin_version":"0","topic":1}"#;
        unsafe { ((*out).write.unwrap())((*out).ctx, JuizBytes::from_slice(b)) };
        0
    }
    extern "C" fn future_topic_info(out: *const JuizBytesSink) -> i64 {
        let b = br#"{"type_name":"bad","abi_version":1,"plugin_name":"bad","plugin_version":"0","topic":2}"#;
        unsafe { ((*out).write.unwrap())((*out).ctx, JuizBytes::from_slice(b)) };
        0
    }
    static mut T: JuizBrokerEntry = JuizBrokerEntry::new(
        topic_info,
        glue::init,
        glue::server_start::<MemTopicBroker>,
        glue::server_stop::<MemTopicBroker>,
        glue::client_connect::<MemTopicBroker>,
        glue::client_request::<MemTopicBroker>,
        glue::client_close::<MemTopicBroker>,
    );
    extern "C" fn t_entry() -> *const JuizBrokerEntry {
        std::ptr::addr_of!(T)
    }
    let t = std::ptr::addr_of_mut!(T);
    let load = || unsafe { BrokerEntry::load(t_entry, "bad", None) };

    // "topic": 1 なのに関数が null
    let err = load().unwrap_err();
    assert!(format!("{err}").contains("no 'topic_imports'"), "{err}");

    // 古い表 (Topic の口より前の大きさ) で "topic" が無ければ読める
    unsafe {
        (*t).info = Some(glue_info_stub);
        (*t).struct_size = BROKER_ENTRY_BASE_SIZE as u32;
    }
    extern "C" fn glue_info_stub(out: *const JuizBytesSink) -> i64 {
        let b = br#"{"type_name":"old","abi_version":1,"plugin_name":"old","plugin_version":"0"}"#;
        unsafe { ((*out).write.unwrap())((*out).ctx, JuizBytes::from_slice(b)) };
        0
    }
    let e = load().unwrap();
    assert!(!e.has_topic_port());

    // 古い表で "topic": 1 はエラー
    unsafe { (*t).info = Some(topic_info) };
    let err = load().unwrap_err();
    assert!(format!("{err}").contains("smaller than"), "{err}");

    // 関数がそろっていれば使える
    unsafe {
        let full = JuizBrokerEntry::new(
            topic_info,
            glue::init,
            glue::server_start::<MemTopicBroker>,
            glue::server_stop::<MemTopicBroker>,
            glue::client_connect::<MemTopicBroker>,
            glue::client_request::<MemTopicBroker>,
            glue::client_close::<MemTopicBroker>,
        )
        .with_topic_port(
            glue::topic_imports::<MemTopicBroker>,
            glue::topic_publish::<MemTopicBroker>,
            glue::topic_write,
            glue::topic_unpublish,
            glue::topic_subscribe::<MemTopicBroker>,
            glue::topic_unsubscribe,
        );
        std::ptr::write(t, full);
    }
    assert!(load().unwrap().has_topic_port());

    // 知らない版は口を使わない (読み込みはエラーにしない)
    unsafe { (*t).info = Some(future_topic_info) };
    let e = load().unwrap();
    assert_eq!(e.info().topic, Some(2));
    assert!(!e.has_topic_port());
}

/// 一覧が変わったことを数えるホストの処理 (§16.10)
#[derive(Default)]
struct CountingHandler {
    echo: EchoHandler,
    changed: std::sync::atomic::AtomicUsize,
}

impl super::host::ServerHandler for CountingHandler {
    fn handle(&self, peer_addr: &str, request: &mut super::host::PluginReader<'_>, reply: super::host::PluginSender<'_>) -> i64 {
        self.echo.handle(peer_addr, request, reply)
    }

    fn topic_imports_changed(&self) {
        self.changed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn imports_changed_reaches_the_host() {
    let e = entry();
    let handler = Arc::new(CountingHandler::default());
    let server = e
        .start_server(&jvalue!({ "topic_loopback": { "from": "out", "to": "in" }, "system_uuid": "u2", "notify": true }), handler.clone())
        .unwrap();
    assert_eq!(server.name(), "memtopic:u2:notified");
    assert_eq!(handler.changed.load(std::sync::atomic::Ordering::SeqCst), 1);
}

extern "C" fn no_handle(
    _ctx: *mut std::ffi::c_void,
    _peer_addr: JuizBytes,
    _request: *const JuizFrameReader,
    _reply: *const JuizFrameSender,
) -> i64 {
    JUIZ_OK
}

/// 読み直しの口を持たない古いホストの表 (handle まで) も読め、知らせる口は何もせずに false (§16.10)
#[test]
fn old_host_table_has_no_imports_changed() {
    let table = JuizBrokerServerHost {
        abi_version: 1,
        struct_size: BROKER_SERVER_HOST_BASE_SIZE as u32,
        ctx: std::ptr::null_mut(),
        handle: Some(no_handle),
        topic_imports_changed: None,
    };
    let host = unsafe { ServerHost::from_raw(&table) }.unwrap();
    assert!(!host.topic_imports_changed());
    let small = JuizBrokerServerHost { struct_size: (BROKER_SERVER_HOST_BASE_SIZE - 1) as u32, ..table };
    assert!(unsafe { ServerHost::from_raw(&small) }.is_err());
}

/// body_desc を持たない古い表 (#672 より前) の値も、グルーとホストが読む (§16.11)
#[test]
fn old_topic_samples_are_read() {
    let routes: Routes = Arc::default();
    let (tx, rx) = mpsc::channel::<Routed>();
    routes.lock().unwrap().insert("in".to_owned(), tx);
    let p: Box<Box<dyn TopicPublisher>> = Box::new(Box::new(MemPublisher { to: "in".to_owned(), routes }));
    let ptr = Box::into_raw(p) as *mut std::ffi::c_void;
    let mut sample = JuizTopicSample::new(TOPIC_ENCODING_MSGPACK, b"\x05");
    sample.struct_size = TOPIC_SAMPLE_BASE_SIZE as u32;
    let code = glue::topic_write(ptr, &sample, std::ptr::null());
    assert_eq!(code, JUIZ_OK);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), (None, b"\x05".to_vec()));
    // 古い表の本体は説明が無いので断る
    sample.encoding = TOPIC_ENCODING_BODY;
    assert!(glue::topic_write(ptr, &sample, std::ptr::null()) < 0);
    glue::topic_unpublish(ptr);
    assert_eq!(unsafe { JuizTopicSample::body_desc_bytes(&sample) }, None);
}

#[test]
fn host_bodies_in_manifest() {
    assert!(host_accepts_topic_bodies(&jvalue!({ "topic_encodings": [1, 2] })));
    assert!(!host_accepts_topic_bodies(&jvalue!({ "topic_encodings": [1] })));
    assert!(!host_accepts_topic_bodies(&jvalue!({})));
}
