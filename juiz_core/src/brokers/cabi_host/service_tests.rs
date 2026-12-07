//! Process の口 (§17) のグルーとホストの道具の確かめ。メモリの中で、取り込んだサービスの呼び出しを、出した Process の
//! 呼び出し口にそのまま渡す試験用のブローカー (memservice) を define_broker_entry! で作り、ホストの道具から読む (§17.7)

use std::sync::{Arc, RwLock};

use super::{BrokerEntry, EchoHandler};
use juiz_sdk::broker_cabi::*;
use crate::prelude::*;

struct MemServiceBroker;

/// 出した Process の呼び出し口 (出していなければ None)
type Slot = Arc<RwLock<Option<ServiceHandler>>>;

struct MemServiceServer {
    /// どの Process に出した口を、どの名前で取り込むか (from → to)
    loopback: (String, String),
    slot: Slot,
}

struct NoClient;
impl ClientHandle for NoClient {
    fn request(&self, _request: FrameSource<'_>, _response: FrameReceiver<'_>) -> Result<(), BrokerError> {
        Err(BrokerError::unavailable("no client"))
    }
}

impl BrokerPlugin for MemServiceBroker {
    const TYPE_NAME: &'static str = "memservice";
    type Server = MemServiceServer;
    type Client = NoClient;

    fn start(manifest: Value, _host: ServerHost) -> Result<(MemServiceServer, String), BrokerError> {
        let lb = &manifest["service_loopback"];
        let s = |k: &str| lb[k].as_str().unwrap_or_default().to_owned();
        Ok((MemServiceServer { loopback: (s("from"), s("to")), slot: Arc::default() }, "memservice".to_owned()))
    }

    fn connect(_manifest: Value) -> Result<NoClient, BrokerError> {
        Ok(NoClient)
    }
}

struct MemClient {
    slot: Slot,
}

impl ServiceClient for MemClient {
    fn call(&self, args: &[u8]) -> Result<Vec<u8>, BrokerError> {
        if args == b"fail" {
            return Err(BrokerError::timeout("no response within 1 ms"));
        }
        let slot = self.slot.read().unwrap();
        let h = slot.as_ref().ok_or_else(|| BrokerError::unavailable("the process is not exported"))?;
        // ホストの断り (JUIZ_BROKER_HOST_REFUSED) の文はグルーが書かないので、ふつうの失敗にして返す
        h.call(args).map_err(|e| BrokerError::error(e.message().to_owned()))
    }
}

/// 出した口。落とすと呼び出し口を外す。処理中の call は slot の読みのロックを持つので、それが戻るのを待つ (§17.5)
struct MemExport {
    slot: Slot,
}

impl ServiceExport for MemExport {}

impl Drop for MemExport {
    fn drop(&mut self) {
        *self.slot.write().unwrap() = None;
    }
}

impl ServerHandle for MemServiceServer {
    fn stop(self) {}

    const SERVICES: bool = true;

    fn service_imports(&self) -> Result<Vec<ServiceDecl>, BrokerError> {
        Ok(vec![ServiceDecl {
            name: self.loopback.1.clone(),
            type_name: "mem_add".to_owned(),
            description: "loopback".to_owned(),
            arguments: vec![ServiceArgument {
                name: "a".to_owned(),
                schema: None,
                default: jvalue!(1),
                description: String::new(),
            }],
            output_schema: None,
        }])
    }

    fn service_open(&self, service: ServiceDecl) -> Result<Option<Box<dyn ServiceClient>>, BrokerError> {
        if service.name != self.loopback.1 {
            return Ok(None);
        }
        Ok(Some(Box::new(MemClient { slot: self.slot.clone() })))
    }

    fn service_export(&self, process: ProcessInfo, handler: ServiceHandler) -> Result<Option<Box<dyn ServiceExport>>, BrokerError> {
        if process.name == "panic" {
            panic!("export panicked");
        }
        if process.name != self.loopback.0 {
            return Ok(None);
        }
        *self.slot.write().unwrap() = Some(handler);
        Ok(Some(Box::new(MemExport { slot: self.slot.clone() })))
    }
}

juiz_sdk::define_broker_entry!(MemServiceBroker, fn memservice_entry);

fn entry() -> Arc<BrokerEntry> {
    unsafe { BrokerEntry::load(memservice_entry, "memservice (test)", None) }.unwrap()
}

fn process(name: &str) -> ProcessInfo {
    ProcessInfo {
        name: name.to_owned(),
        namespace: String::new(),
        short_name: name.to_owned(),
        type_name: "add".to_owned(),
        identifier: format!("core://core/process/{name}::add"),
        kind: "process".to_owned(),
        arguments: vec![],
        output_schema: None,
    }
}

#[test]
fn info_has_service_and_others_do_not() {
    let e = entry();
    assert_eq!(e.info().service, Some(SERVICE_PORT_VERSION));
    assert!(e.has_service_port());
    // Topic の口は書かない
    assert!(!e.has_topic_port());
    // Process の口を書かないブローカー (tests.rs の mem) は "service" を書かない
    let mem = unsafe { BrokerEntry::load(super::tests::broker_factory_cabi, "mem (test)", None) }.unwrap();
    assert_eq!(mem.info().service, None);
    assert!(!mem.has_service_port());
    let server = mem.start_server(&jvalue!({}), Arc::new(EchoHandler::default())).unwrap();
    assert!(!server.has_service_port());
    assert!(server.service_imports().is_err());
}

#[test]
fn import_export_and_call() {
    let e = entry();
    let server = e
        .start_server(&jvalue!({ "service_loopback": { "from": "add", "to": "remote_add" } }), Arc::new(EchoHandler::default()))
        .unwrap();
    assert!(server.has_service_port());

    let imports = server.service_imports().unwrap();
    assert_eq!(imports.len(), 1);
    assert_eq!(imports[0].name, "remote_add");
    assert_eq!(imports[0].arguments[0].default, jvalue!(1));

    // 使わないサービスは None
    let mut other = imports[0].clone();
    other.name = "other".to_owned();
    assert!(server.service_open(&other).unwrap().is_none());
    let client = server.service_open(&imports[0]).unwrap().expect("memservice opens 'remote_add'");

    // まだ出していないので相手がいない
    let f = client.call(b"\x80").unwrap_err();
    assert_eq!(f.code, JUIZ_BROKER_UNAVAILABLE);
    assert!(f.message.contains("not exported"), "{f}");

    // 出さない Process は None
    assert!(server.service_export(&process("other"), Arc::new(|_| Ok(vec![]))).unwrap().is_none());
    let export = server
        .service_export(
            &process("add"),
            Arc::new(|args: &[u8]| match args {
                b"refuse" => Err("the process failed".to_owned()),
                b"panic" => panic!("call panicked"),
                _ => Ok([b"ok:".as_slice(), args].concat()),
            }),
        )
        .unwrap()
        .expect("memservice exports 'add'");

    // 取り込んだサービスを呼ぶと、出した Process の口が呼ばれる
    assert_eq!(client.call(b"\x01").unwrap(), b"ok:\x01".to_vec());
    // ホストの失敗と panic は文になって戻る
    let f = client.call(b"refuse").unwrap_err();
    assert!(f.message.contains("the process failed"), "{f}");
    let f = client.call(b"panic").unwrap_err();
    assert!(f.message.contains("call panicked"), "{f}");
    // プラグインの失敗のコードはそのまま
    let f = client.call(b"fail").unwrap_err();
    assert_eq!(f.code, JUIZ_BROKER_TIMEOUT);
    assert!(f.message.contains("no response"), "{f}");

    // panic は境界を越えずにコードになる
    let err = server.service_export(&process("panic"), Arc::new(|_| Ok(vec![]))).err().expect("export panicked");
    assert!(format!("{err:#}").contains("export panicked"), "{err:#}");

    // 出すのをやめたら、もう呼べない
    export.close();
    export.close();
    assert!(export.is_closed());
    let f = client.call(b"\x01").unwrap_err();
    assert_eq!(f.code, JUIZ_BROKER_UNAVAILABLE);

    // サーバーを止めると、残っている取り込みも閉じ、呼ぶとエラー
    drop(server);
    assert!(client.is_closed());
    let f = client.call(b"\x01").unwrap_err();
    assert!(f.message.contains("stopped"), "{f}");
}

#[test]
fn service_port_is_checked_on_load() {
    extern "C" fn service_info(out: *const JuizBytesSink) -> i64 {
        let b = br#"{"type_name":"bad","abi_version":1,"plugin_name":"bad","plugin_version":"0","service":1}"#;
        unsafe { ((*out).write.unwrap())((*out).ctx, JuizBytes::from_slice(b)) };
        0
    }
    extern "C" fn future_service_info(out: *const JuizBytesSink) -> i64 {
        let b = br#"{"type_name":"bad","abi_version":1,"plugin_name":"bad","plugin_version":"0","service":2}"#;
        unsafe { ((*out).write.unwrap())((*out).ctx, JuizBytes::from_slice(b)) };
        0
    }
    extern "C" fn topic_info(out: *const JuizBytesSink) -> i64 {
        let b = br#"{"type_name":"old","abi_version":1,"plugin_name":"old","plugin_version":"0","topic":1}"#;
        unsafe { ((*out).write.unwrap())((*out).ctx, JuizBytes::from_slice(b)) };
        0
    }
    static mut T: JuizBrokerEntry = JuizBrokerEntry::new(
        service_info,
        glue::init,
        glue::server_start::<MemServiceBroker>,
        glue::server_stop::<MemServiceBroker>,
        glue::client_connect::<MemServiceBroker>,
        glue::client_request::<MemServiceBroker>,
        glue::client_close::<MemServiceBroker>,
    );
    extern "C" fn t_entry() -> *const JuizBrokerEntry {
        std::ptr::addr_of!(T)
    }
    let t = std::ptr::addr_of_mut!(T);
    let load = || unsafe { BrokerEntry::load(t_entry, "bad", None) };

    // "service": 1 なのに関数が null
    let err = load().unwrap_err();
    assert!(format!("{err}").contains("no 'service_imports'"), "{err}");

    // Process の口より前の表 (#673 より前の juiz_sdk、Topic の口まで) は、Topic の口だけで読める
    unsafe {
        let old = JuizBrokerEntry::new(
            topic_info,
            glue::init,
            glue::server_start::<MemServiceBroker>,
            glue::server_stop::<MemServiceBroker>,
            glue::client_connect::<MemServiceBroker>,
            glue::client_request::<MemServiceBroker>,
            glue::client_close::<MemServiceBroker>,
        )
        .with_topic_port(
            glue::topic_imports::<MemServiceBroker>,
            glue::topic_publish::<MemServiceBroker>,
            glue::topic_write,
            glue::topic_unpublish,
            glue::topic_subscribe::<MemServiceBroker>,
            glue::topic_unsubscribe,
        );
        std::ptr::write(t, old);
        (*t).struct_size = BROKER_ENTRY_TOPIC_SIZE as u32;
    }
    let e = load().unwrap();
    assert!(e.has_topic_port());
    assert!(!e.has_service_port());

    // 古い表で "service": 1 はエラー
    unsafe { (*t).info = Some(service_info) };
    let err = load().unwrap_err();
    assert!(format!("{err}").contains("smaller than"), "{err}");

    // 関数がそろっていれば使える
    unsafe {
        let full = JuizBrokerEntry::new(
            service_info,
            glue::init,
            glue::server_start::<MemServiceBroker>,
            glue::server_stop::<MemServiceBroker>,
            glue::client_connect::<MemServiceBroker>,
            glue::client_request::<MemServiceBroker>,
            glue::client_close::<MemServiceBroker>,
        )
        .with_service_port(
            glue::service_imports::<MemServiceBroker>,
            glue::service_open::<MemServiceBroker>,
            glue::service_call,
            glue::service_close,
            glue::service_export::<MemServiceBroker>,
            glue::service_unexport,
        );
        std::ptr::write(t, full);
    }
    assert!(load().unwrap().has_service_port());

    // 知らない版は口を使わない (読み込みはエラーにしない)
    unsafe { (*t).info = Some(future_service_info) };
    let e = load().unwrap();
    assert_eq!(e.info().service, Some(2));
    assert!(!e.has_service_port());
}
