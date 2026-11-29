//! 試験用の TCP ブローカー (ブローカーのプラグインの C ABI、docs/spec/broker-plugin-abi.md、issue #636)
//!
//! juiz_sdk のグルー ([`juiz_sdk::broker_cabi`]) だけで作った C ABI のブローカー。juiz_core には依存しない。
//! フレームの中身は読まず、長さ (u64 LE) を前に付けて TCP で送る (§5.1 の「ストリームのプラグインは
//! 自分の形で長さを付ける」)。サーバーは接続ごとにスレッドを 1 本作り、クライアントは接続を使い回す。
//! 速さは考えていない。conf の種類名は `tcptest`、プラグインの名前は `tcp_test_broker`。
//!
//! manifest のキー: `host` (既定 0.0.0.0)、`port` (既定 7510、0 は空いているポート)、`name` (クライアント)、
//! `timeout_ms` (クライアントの応答の待ち時間、既定 10000)、
//! `topic_loopback` (サーバー、`{ from: <Topic>, to: <Topic>, schema: <型参照>, delay_ms: <ミリ秒> }`)、
//! `service_loopback` (サーバー、`{ from: <Process>, to: <Process>, type_name, arguments, output_schema }`)
//!
//! Topic の口 (§16.7): `topic_loopback` があると、`from` の Topic に書かれた値を `to` の Topic の取り込みとして
//! 返す。同じ System の中で、出す・取り込むの両方と、取り込んだ値を書き戻さないこと (§16.4) を試せる。
//! 取り込みの値は専用のスレッドから順に deliver する (§16.5)。
//! `delay_ms` を書くと、`to` は起動の時点では一覧 (topic_imports) に無く、その時間の後に一覧に足して
//! ホストに知らせる (§16.10 の読み直しの試験)。
//!
//! Process の口 (§17.7): `service_loopback` があると、`to` の名前の Process を取り込み (一覧の型は conf の
//! `type_name`・`arguments`・`output_schema`)、それを呼ぶと `from` の Process に出した口 (`call`) をそのまま呼ぶ。
//! 同じ System の中で、出す・取り込むの両方を試せる。出した Process の名前は [`exported_processes`] で数える。

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use juiz_sdk::broker_cabi::{
    BrokerError, BrokerPlugin, ClientHandle, FrameReceiver, FrameSource, ProcessInfo, ServerHandle, ServerHost,
    ServiceArgument, ServiceClient, ServiceDecl, ServiceExport, ServiceHandler, TopicDecl, TopicInfo, TopicPublisher,
    TopicSink, TopicSubscriber, JUIZ_BROKER_FRAME_ERROR, JUIZ_BROKER_SEND_FAILED,
};
use juiz_sdk::log;
use serde_json::Value;

/// ブローカーの種類名
pub const TYPE_NAME: &str = "tcptest";
/// 既定のポート
pub const DEFAULT_PORT: u16 = 7510;
/// manifest に timeout_ms が無いときの応答の待ち時間
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// 要求の合間に、止める知らせを確かめる間隔
const POLL: Duration = Duration::from_millis(100);
/// 読み書きのバッファ
const BUF: usize = 64 << 10;

pub struct TcpTestBroker;

juiz_sdk::export_broker_plugin!(TcpTestBroker);

/// IPv6 のアドレスは [] で囲む
fn host_port_string(host: &str, port: u16) -> String {
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V6(_)) => format!("[{host}]:{port}"),
        _ => format!("{host}:{port}"),
    }
}

fn manifest_port(manifest: &Value) -> Result<u16, BrokerError> {
    match manifest.get("port") {
        None | Some(Value::Null) => Ok(DEFAULT_PORT),
        Some(p) => p
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| BrokerError::error(format!("invalid port {p}"))),
    }
}

impl BrokerPlugin for TcpTestBroker {
    const TYPE_NAME: &'static str = TYPE_NAME;
    const DEFAULT_PORT: Option<u16> = Some(DEFAULT_PORT);
    type Server = Server;
    type Client = Client;

    fn start(manifest: Value, host: ServerHost) -> Result<(Server, String), BrokerError> {
        let bind_host = manifest.get("host").and_then(|v| v.as_str()).unwrap_or("0.0.0.0").to_owned();
        let port = manifest_port(&manifest)?;
        let where_ = host_port_string(&bind_host, port);
        let listener = TcpListener::bind(where_.as_str())
            .map_err(|e| BrokerError::error(format!("can not listen on {where_}. {e}")))?;
        let local = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let ip = if local.ip().is_unspecified() { "127.0.0.1".to_owned() } else { local.ip().to_string() };
        let name = host_port_string(&ip, local.port());
        let stop = Arc::new(AtomicBool::new(false));
        let conns: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();
        let accept = {
            let stop = stop.clone();
            let conns = conns.clone();
            std::thread::Builder::new()
                .name("tcptest_accept".to_owned())
                .spawn(move || accept_loop(listener, host, stop, conns))?
        };
        log::info!("tcptest: listening on {name}");
        let loopback = Loopback::from_manifest(&manifest)?;
        // delay_ms: 後から一覧に足して知らせる (§16.10)
        let ready = Arc::new(AtomicBool::new(loopback.as_ref().is_none_or(|lb| lb.delay.is_none())));
        let late = match loopback.as_ref().and_then(|lb| lb.delay) {
            Some(delay) => {
                let stop = stop.clone();
                let ready = ready.clone();
                Some(std::thread::Builder::new().name("tcptest_late_import".to_owned()).spawn(move || {
                    let until = std::time::Instant::now() + delay;
                    while std::time::Instant::now() < until {
                        if stop.load(Ordering::SeqCst) {
                            return;
                        }
                        std::thread::sleep(POLL);
                    }
                    ready.store(true, Ordering::SeqCst);
                    let told = host.topic_imports_changed();
                    log::debug!("tcptest: the topic to import is added (told the host: {told})");
                })?)
            }
            None => None,
        };
        let service = ServiceLoopback::from_manifest(&manifest)?;
        Ok((
            Server {
                stop,
                accept: Some(accept),
                conns,
                loopback,
                route: Arc::default(),
                ready,
                late,
                service,
                service_slot: Arc::default(),
            },
            name,
        ))
    }

    fn connect(manifest: Value) -> Result<Client, BrokerError> {
        let name = manifest
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| BrokerError::error("the manifest has no 'name'"))?
            .to_owned();
        let timeout = match manifest.get("timeout_ms").and_then(|v| v.as_u64()) {
            Some(0) => return Err(BrokerError::error("timeout_ms must be positive")),
            Some(ms) => Duration::from_millis(ms),
            None => DEFAULT_TIMEOUT,
        };
        // つながるかをここで確かめる (つながらなければ BrokerProxy を作るところでエラーにする)。接続は使い回す
        let client = Client { name, timeout, pool: Mutex::new(Vec::new()) };
        let first = client.take_conn()?;
        client.pool.lock().unwrap_or_else(|e| e.into_inner()).push(first);
        Ok(client)
    }
}

// ---- サーバー ----

pub struct Server {
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
    conns: Arc<Mutex<Vec<JoinHandle<()>>>>,
    loopback: Option<Loopback>,
    /// `to` の取り込みのスレッドへの送り口。取り込んでいる間だけ
    route: Route,
    /// `to` が一覧 (topic_imports) にあるか (delay_ms の後で true)
    ready: Arc<AtomicBool>,
    /// delay_ms の後で一覧に足すスレッド
    late: Option<JoinHandle<()>>,
    /// conf の service_loopback
    service: Option<ServiceLoopback>,
    /// `from` の Process に出した口 (出していなければ None)
    service_slot: ServiceSlot,
}

type ServiceSlot = Arc<std::sync::RwLock<Option<ServiceHandler>>>;

/// conf の service_loopback (§17.7)
struct ServiceLoopback {
    from: String,
    decl: ServiceDecl,
}

impl ServiceLoopback {
    fn from_manifest(manifest: &Value) -> Result<Option<ServiceLoopback>, BrokerError> {
        let Some(lb) = manifest.get("service_loopback").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let name = |k: &str| {
            lb.get(k)
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned())
                .ok_or_else(|| BrokerError::error(format!("service_loopback has no '{k}' ({lb})")))
        };
        let arguments: Vec<ServiceArgument> = match lb.get("arguments") {
            None | Some(Value::Null) => Vec::new(),
            Some(a) => serde_json::from_value(a.clone())
                .map_err(|e| BrokerError::error(format!("service_loopback.arguments is not valid ({e})")))?,
        };
        Ok(Some(ServiceLoopback {
            from: name("from")?,
            decl: ServiceDecl {
                name: name("to")?,
                type_name: name("type_name")?,
                description: format!("tcptest loopback to {}", name("from")?),
                arguments,
                output_schema: lb.get("output_schema").filter(|v| !v.is_null()).cloned(),
            },
        }))
    }
}

/// 出した Process の名前 (試験で数える)
static EXPORTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// ブローカーに渡され (service_export)、出した Process の名前の並び。試験が数える
pub fn exported_processes() -> Vec<String> {
    EXPORTED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `to` の呼び出しを `from` に出した口へ渡す
struct LoopbackClient {
    slot: ServiceSlot,
    from: String,
}

impl ServiceClient for LoopbackClient {
    fn call(&self, args: &[u8]) -> Result<Vec<u8>, BrokerError> {
        let slot = self.slot.read().unwrap_or_else(|e| e.into_inner());
        let h = slot
            .as_ref()
            .ok_or_else(|| BrokerError::unavailable(format!("tcptest: process '{}' is not exported", self.from)))?;
        // ホストの断り (JUIZ_BROKER_HOST_REFUSED) の文はグルーが書かないので、ふつうの失敗にして返す
        h.call(args).map_err(|e| BrokerError::error(e.message().to_owned()))
    }
}

/// `from` に出した口。落とすと外す。処理中の call は slot の読みのロックを持つので、それが戻るのを待つ (§17.5)
struct LoopbackExport {
    slot: ServiceSlot,
    name: String,
}

impl ServiceExport for LoopbackExport {}

impl Drop for LoopbackExport {
    fn drop(&mut self) {
        *self.slot.write().unwrap_or_else(|e| e.into_inner()) = None;
        EXPORTED.lock().unwrap_or_else(|e| e.into_inner()).retain(|n| n != &self.name);
    }
}

/// 送る値。本体 (画像など、§16.11) なら説明付き
type Routed = (Option<juiz_sdk::frame::BodyDesc>, Vec<u8>);
type Route = Arc<Mutex<Option<mpsc::Sender<Routed>>>>;

/// conf の topic_loopback
struct Loopback {
    from: String,
    to: String,
    schema: Option<Value>,
    /// `to` を一覧に足すまでの時間 (§16.10 の試験)
    delay: Option<Duration>,
}

impl Loopback {
    fn from_manifest(manifest: &Value) -> Result<Option<Loopback>, BrokerError> {
        let Some(lb) = manifest.get("topic_loopback").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let name = |k: &str| {
            lb.get(k)
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned())
                .ok_or_else(|| BrokerError::error(format!("topic_loopback has no '{k}' ({lb})")))
        };
        Ok(Some(Loopback {
            from: name("from")?,
            to: name("to")?,
            schema: lb.get("schema").filter(|v| !v.is_null()).cloned(),
            delay: lb.get("delay_ms").and_then(|v| v.as_u64()).map(Duration::from_millis),
        }))
    }
}

/// `from` に出した値を `to` の取り込みのスレッドへ送る
struct LoopbackPublisher {
    /// `from` の Topic の名前 (数え上げ用)
    topic: String,
    route: Route,
}

impl TopicPublisher for LoopbackPublisher {
    fn write(&self, value: &[u8]) -> Result<(), BrokerError> {
        LOOPBACK_WRITTEN.fetch_add(1, Ordering::SeqCst);
        *WRITTEN_TO.lock().unwrap_or_else(|e| e.into_inner()).entry(self.topic.clone()).or_default() += 1;
        // 待たずに戻る (§16.5)
        if let Some(tx) = self.route.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send((None, value.to_vec()));
        }
        Ok(())
    }

    /// 本体 (画像、§16.11) もそのまま返す
    fn write_body(&self, desc: &juiz_sdk::frame::BodyDesc, body: &[u8]) -> Result<(), BrokerError> {
        LOOPBACK_BODIES.fetch_add(1, Ordering::SeqCst);
        if let Some(tx) = self.route.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send((Some(desc.clone()), body.to_vec()));
        }
        Ok(())
    }
}

/// `to` の取り込み。落とすと送り口を外し、deliver のスレッドが終わるのを待つ (§16.5)
struct LoopbackSubscriber {
    route: Route,
    thread: Option<JoinHandle<()>>,
}

impl TopicSubscriber for LoopbackSubscriber {}

impl Drop for LoopbackSubscriber {
    fn drop(&mut self) {
        self.route.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// `from` に書かれた値の数 (テスト用。プロセスの中の tcptest のサーバー全部の合計)
pub fn loopback_written() -> u64 {
    LOOPBACK_WRITTEN.load(Ordering::SeqCst)
}

static LOOPBACK_WRITTEN: AtomicU64 = AtomicU64::new(0);

/// Topic `from` に書かれた値の数 (テスト用。並行に走るほかのテストの値を数えない)
pub fn loopback_written_to(topic: &str) -> u64 {
    WRITTEN_TO.lock().unwrap_or_else(|e| e.into_inner()).get(topic).copied().unwrap_or(0)
}

static WRITTEN_TO: Mutex<std::collections::BTreeMap<String, u64>> = Mutex::new(std::collections::BTreeMap::new());

/// `from` に書かれた本体 (画像、§16.11) の数 (テスト用。loopback_written とは別に数える)
pub fn loopback_bodies() -> u64 {
    LOOPBACK_BODIES.load(Ordering::SeqCst)
}

static LOOPBACK_BODIES: AtomicU64 = AtomicU64::new(0);

/// `from` に topic_publish が呼ばれた回数分の、渡された型の名前 (型が無ければ None。テスト用)
pub fn loopback_published() -> Vec<Option<String>> {
    LOOPBACK_PUBLISHED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

static LOOPBACK_PUBLISHED: Mutex<Vec<Option<String>>> = Mutex::new(Vec::new());

fn accept_loop(listener: TcpListener, host: ServerHost, stop: Arc<AtomicBool>, conns: Arc<Mutex<Vec<JoinHandle<()>>>>) {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let stop = stop.clone();
                let spawned = std::thread::Builder::new()
                    .name("tcptest_conn".to_owned())
                    .spawn(move || {
                        if let Err(e) = serve(stream, peer, host, &stop) {
                            log::debug!("tcptest: the connection from {peer} is closed. {e}");
                        }
                    });
                match spawned {
                    Ok(t) => {
                        let mut conns = conns.lock().unwrap_or_else(|e| e.into_inner());
                        conns.retain(|t| !t.is_finished());
                        conns.push(t);
                    }
                    Err(e) => log::error!("tcptest: can not start a thread for {peer}. {e}"),
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                log::warn!("tcptest: accept failed. {e}");
                std::thread::sleep(POLL);
            }
        }
    }
}

/// 次の要求の長さを読む。要求の合間に止められたら None
fn read_len(stream: &mut BufReader<TcpStream>, stop: &AtomicBool) -> io::Result<Option<u64>> {
    let mut buf = [0u8; 8];
    let mut got = 0;
    // 合間だけ待ち時間を付け、止める知らせを確かめる
    stream.get_ref().set_read_timeout(Some(POLL))?;
    while got < 8 {
        if stop.load(Ordering::SeqCst) && got == 0 {
            return Ok(None);
        }
        match stream.read(&mut buf[got..]) {
            Ok(0) => {
                return if got == 0 { Ok(None) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
            }
            Ok(n) => got += n,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
    }
    stream.get_ref().set_read_timeout(None)?;
    Ok(Some(u64::from_le_bytes(buf)))
}

/// 1 つの接続の要求を順に処理する
fn serve(stream: TcpStream, peer: SocketAddr, host: ServerHost, stop: &AtomicBool) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    let writer = stream.try_clone()?;
    let mut reader = BufReader::with_capacity(BUF, stream);
    let peer = peer.to_string();
    while let Some(len) = read_len(&mut reader, stop)? {
        let mut body = (&mut reader).take(len);
        let r = host.handle(&peer, &mut body, Some(len), |frame: FrameSource<'_>| {
            let mut w = BufWriter::with_capacity(BUF, &writer);
            w.write_all(&frame.len().to_le_bytes())?;
            frame.write_to(&mut w)?;
            w.flush()?;
            Ok(())
        });
        // ホストが読み終えなかった分は読み飛ばし、区切りを保つ (長さはこちらで付けているので分かる)
        if body.limit() > 0 {
            io::copy(&mut body, &mut io::sink())?;
        }
        match r {
            Ok(()) => {}
            Err(e) if e.code() == JUIZ_BROKER_SEND_FAILED => {
                return Err(io::Error::other(format!("sending a response failed. {e}")));
            }
            Err(e) if e.code() == JUIZ_BROKER_FRAME_ERROR => log::warn!("tcptest: {peer}: {e}"),
            Err(e) => return Err(io::Error::other(e.to_string())),
        }
    }
    Ok(())
}

impl ServerHandle for Server {
    const TOPICS: bool = true;
    const TOPIC_BODIES: bool = true;

    fn topic_imports(&self) -> Result<Vec<TopicDecl>, BrokerError> {
        if !self.ready.load(Ordering::SeqCst) {
            return Ok(Vec::new());
        }
        Ok(self
            .loopback
            .iter()
            .map(|lb| TopicDecl { name: lb.to.clone(), schema: lb.schema.clone() })
            .collect())
    }

    fn topic_publish(&self, topic: TopicInfo) -> Result<Option<Box<dyn TopicPublisher>>, BrokerError> {
        match self.loopback.as_ref() {
            Some(lb) if lb.from == topic.name => {
                let schema = topic.schema.as_ref().and_then(|s| s["name"].as_str()).map(|s| s.to_owned());
                LOOPBACK_PUBLISHED.lock().unwrap_or_else(|e| e.into_inner()).push(schema);
                log::debug!("tcptest: publishing topic '{}' (schema: {:?})", topic.name, topic.schema.as_ref().map(|s| &s["name"]));
                Ok(Some(Box::new(LoopbackPublisher { topic: topic.name.clone(), route: self.route.clone() })))
            }
            _ => Ok(None),
        }
    }

    fn topic_subscribe(&self, topic: TopicInfo, sink: TopicSink) -> Result<Option<Box<dyn TopicSubscriber>>, BrokerError> {
        match self.loopback.as_ref() {
            Some(lb) if lb.to == topic.name => {
                let (tx, rx) = mpsc::channel::<Routed>();
                *self.route.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
                let name = topic.name.clone();
                let thread = std::thread::Builder::new().name("tcptest_topic".to_owned()).spawn(move || {
                    // 送り口が外れると rx が終わる
                    for (desc, v) in rx {
                        let r = match desc {
                            Some(d) => sink.deliver_body(&d, &v),
                            None => sink.deliver(&v),
                        };
                        if let Err(e) = r {
                            log::debug!("tcptest: topic '{name}': deliver failed. {e}");
                        }
                    }
                })?;
                Ok(Some(Box::new(LoopbackSubscriber { route: self.route.clone(), thread: Some(thread) })))
            }
            _ => Ok(None),
        }
    }

    const SERVICES: bool = true;

    fn service_imports(&self) -> Result<Vec<ServiceDecl>, BrokerError> {
        Ok(self.service.iter().map(|s| s.decl.clone()).collect())
    }

    fn service_open(&self, service: ServiceDecl) -> Result<Option<Box<dyn ServiceClient>>, BrokerError> {
        match self.service.as_ref() {
            Some(s) if s.decl.name == service.name => {
                Ok(Some(Box::new(LoopbackClient { slot: self.service_slot.clone(), from: s.from.clone() })))
            }
            _ => Ok(None),
        }
    }

    fn service_export(&self, process: ProcessInfo, handler: ServiceHandler) -> Result<Option<Box<dyn ServiceExport>>, BrokerError> {
        match self.service.as_ref() {
            Some(s) if s.from == process.name => {
                log::debug!("tcptest: exporting process '{}' ({})", process.name, process.kind);
                *self.service_slot.write().unwrap_or_else(|e| e.into_inner()) = Some(handler);
                EXPORTED.lock().unwrap_or_else(|e| e.into_inner()).push(process.name.clone());
                Ok(Some(Box::new(LoopbackExport { slot: self.service_slot.clone(), name: process.name })))
            }
            _ => Ok(None),
        }
    }

    fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
        if let Some(t) = self.late.take() {
            let _ = t.join();
        }
        // 処理中の要求が終わるまで待つ (§5.3)。合間の接続は POLL のうちに抜ける
        let conns = std::mem::take(&mut *self.conns.lock().unwrap_or_else(|e| e.into_inner()));
        for t in conns {
            let _ = t.join();
        }
        log::debug!("tcptest: stopped");
    }
}

// ---- クライアント ----

pub struct Client {
    name: String,
    timeout: Duration,
    /// 使い終わった接続。同時の要求には別の接続を開く
    pool: Mutex<Vec<TcpStream>>,
}

impl Client {
    /// `<host>:<port>` (ポートを省くと 7510) を繋ぎ先にする。IPv4 を優先する
    fn resolve(&self) -> Result<SocketAddr, BrokerError> {
        let name = self.name.as_str();
        let with_port = match name.parse::<SocketAddr>() {
            Ok(a) => a.to_string(),
            Err(_) if name.rsplit_once(':').is_some_and(|(h, p)| !h.contains(':') && p.parse::<u16>().is_ok()) => name.to_owned(),
            Err(_) => host_port_string(name.trim_start_matches('[').trim_end_matches(']'), DEFAULT_PORT),
        };
        let addrs: Vec<SocketAddr> = with_port
            .to_socket_addrs()
            .map_err(|e| BrokerError::unavailable(format!("can not resolve '{name}'. {e}")))?
            .collect();
        addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| addrs.first())
            .copied()
            .ok_or_else(|| BrokerError::unavailable(format!("can not resolve '{name}'")))
    }

    fn take_conn(&self) -> Result<TcpStream, BrokerError> {
        if let Some(s) = self.pool.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Ok(s);
        }
        let addr = self.resolve()?;
        let s = TcpStream::connect_timeout(&addr, self.timeout)
            .map_err(|e| BrokerError::unavailable(format!("can not connect to {addr}. {e}")))?;
        s.set_nodelay(true)?;
        Ok(s)
    }

    fn no_response(&self) -> BrokerError {
        BrokerError::timeout(format!("no response within {} ms", self.timeout.as_millis()))
    }
}

impl ClientHandle for Client {
    fn request(&self, request: FrameSource<'_>, response: FrameReceiver<'_>) -> Result<(), BrokerError> {
        let stream = self.take_conn()?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        {
            let mut w = BufWriter::with_capacity(BUF, &stream);
            w.write_all(&request.len().to_le_bytes())?;
            request.write_to(&mut w)?;
            w.flush()?;
        }
        let mut reader = BufReader::with_capacity(BUF, &stream);
        let mut len = [0u8; 8];
        if let Err(e) = reader.read_exact(&mut len) {
            return Err(match e.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => self.no_response(),
                _ => BrokerError::unavailable(format!("{}: the connection was closed. {e}", self.name)),
            });
        }
        let len = u64::from_le_bytes(len);
        let mut body = (&mut reader).take(len);
        response.receive(&mut body, Some(len)).map_err(|e| match e.code() {
            juiz_sdk::broker_cabi::JUIZ_BROKER_TIMEOUT => self.no_response(),
            _ => e,
        })?;
        // 読み終えて区切りが保てた接続だけを使い回す (待ち時間切れの接続には遅れた応答が来うる)
        if body.limit() == 0 && reader.buffer().is_empty() {
            drop(reader);
            self.pool.lock().unwrap_or_else(|e| e.into_inner()).push(stream);
        }
        Ok(())
    }
}
