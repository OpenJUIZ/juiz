//! C ABI のブローカーの Topic の口のホスト側 (docs/spec/broker-plugin-abi.md §16.4、issue #667)
//!
//! ブローカーのサーバーが Topic の口を持つ (info の `"topic": 1`) とき、[`CabiTopicPort`] を作って System に登録する。
//!
//! - 出す: この System の Process が publish する Topic ごとに `topic_publish` を 1 回呼び、返ったハンドルを
//!   [`ExternalTopicWriter`] として Topic に足す。Topic の関数が値を受けるたびに `topic_write` で渡す
//! - 取り込む: 起動の後に `topic_imports` を 1 回呼び、一覧の Topic を作り、ブローカーを publish 側として登録し、
//!   `topic_subscribe` で渡した sink の `deliver` から Topic に push する
//! - 読み直す: プラグインが一覧の変わったことを知らせたら (§16.10)、別のスレッドで `topic_imports` を読み直し、
//!   まだ見ていない名前の Topic だけを取り込む ([`ImportsWatch`])
//! - 止める: ハンドルをすべて閉じてから `server_stop` (CabiBroker::stop)

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use juiz_sdk::broker_cabi::host::{RunningServer, TopicPublisherHandle, TopicSubscriberHandle};
use juiz_sdk::broker_cabi::{TopicInfo, JUIZ_BROKER_HOST_REFUSED, JUIZ_OK, TOPIC_ENCODING_BODY, TOPIC_ENCODING_MSGPACK};
use juiz_sdk::frame::{capsule_from_body_bytes, BodyDesc, SharedBody};
use juiz_sdk::identifier::split_namespace;
use juiz_sdk::types::TypeSchema;

use crate::brokers::CoreBrokerPtr;
use crate::prelude::*;
use crate::topics::{ExternalTopicWriter, TopicPort, TopicPtr};

/// 1 つの Topic に出しているかどうか
struct Published {
    /// 型付きで topic_publish を呼んだか。型の無い呼び出しの後に型付きの Process が来たら呼び直す (§16.4 の出すの 1)
    typed: bool,
    /// プラグインが返したハンドル (null なら None)
    writer: Option<Arc<CabiTopicWriter>>,
}

#[derive(Default)]
struct PortState {
    published: HashMap<String, Published>,
    subscribers: Vec<TopicSubscriberHandle>,
    /// 取り込んだ Topic とその型
    imports: Vec<(String, Option<TypeSchema>)>,
    /// topic_imports の一覧で見た名前 (取り込めなかったものも)。読み直しでは、これに無い名前だけを取り込む (§16.10)
    seen: HashSet<String>,
}

/// C ABI のブローカーの Topic の口。CabiBroker が起動したときに作り、CoreStore の topic_ports に登録する
pub struct CabiTopicPort {
    key: String,
    server: Arc<Mutex<Option<RunningServer>>>,
    closed: Arc<AtomicBool>,
    state: Mutex<PortState>,
    /// 読み直しを 1 つずつにする
    reimporting: Mutex<()>,
}

impl CabiTopicPort {
    pub(crate) fn new(key: String, server: Arc<Mutex<Option<RunningServer>>>) -> Arc<Self> {
        Arc::new(CabiTopicPort {
            key,
            server,
            closed: Arc::new(AtomicBool::new(false)),
            state: Mutex::new(PortState::default()),
            reimporting: Mutex::new(()),
        })
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, PortState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 取り込みを始め、もうある Topic に出し、System に登録する (§16.4)。CoreBroker のロックを取る
    pub(crate) fn attach(self: &Arc<Self>, core_broker: &CoreBrokerPtr) -> JuizResult<()> {
        let mut cb = core_broker.lock_mut()?;
        let worker = cb.worker_mut();
        self.import_topics(worker);
        // 起動より前からある Topic のうち、この System の Process が publish しているもの
        let topics: Vec<TopicPtr> = worker.store().topics.values().cloned().collect();
        for topic in topics {
            if topic.num_local_publishers().unwrap_or(0) > 0 {
                let schema = topic.local_publisher_schema().unwrap_or(None);
                self.on_publish(&topic, schema.as_ref());
            }
        }
        let port: Arc<dyn TopicPort> = self.clone();
        worker.store_mut().topic_ports.push(port);
        Ok(())
    }

    fn import_topics(self: &Arc<Self>, worker: &mut crate::core::CoreWorker) {
        let decls = {
            let server = self.server.lock().unwrap_or_else(|e| e.into_inner());
            let Some(server) = server.as_ref() else {
                return;
            };
            match server.topic_imports() {
                Ok(d) => d,
                Err(e) => {
                    log::error!("{}: reading the topics to import failed. {e:#}", self.key);
                    return;
                }
            }
        };
        for decl in decls {
            // 一覧で見た名前は 2 度取り込まない (読み直し、§16.10)
            if !self.lock_state().seen.insert(decl.name.clone()) {
                continue;
            }
            if let Err(e) = self.import_topic(worker, &decl.name, decl.schema) {
                log::error!("{}: topic '{}' is not imported. {e:#}", self.key, decl.name);
            }
        }
    }

    fn import_topic(self: &Arc<Self>, worker: &mut crate::core::CoreWorker, name: &str, schema: Option<Value>) -> JuizResult<()> {
        let schema: Option<TypeSchema> = match schema {
            None | Some(Value::Null) => None,
            Some(v) => Some(serde_json::from_value(v).map_err(|e| juiz_sdk::anyhow::anyhow!("the schema is not a type reference ({e})"))?),
        };
        if let Some(s) = schema.as_ref() {
            s.validate().map_err(juiz_sdk::types::type_error)?;
        }
        let topic = worker.create_topic(name.to_owned())?;
        // 今つながっている subscribe 側と型を比べる。互換でなければ取り込まない (§16.4 の取り込むの 2)
        topic.check_publisher(schema.as_ref())?;
        topic.set_external_publisher(&self.key, schema.clone())?;
        let info = topic_info(name, schema.as_ref())?;
        let key = self.key.clone();
        let target = topic.clone();
        let deliver =
            Arc::new(move |encoding: u32, bytes: &[u8], desc: &[u8]| -> i64 { deliver(&target, &key, encoding, bytes, desc) });
        let sub = {
            let server = self.server.lock().unwrap_or_else(|e| e.into_inner());
            let Some(server) = server.as_ref() else {
                return Ok(());
            };
            server.topic_subscribe(&info, deliver)
        };
        match sub {
            Ok(Some(h)) => {
                log::info!("{}: topic '{name}' is imported", self.key);
                let mut st = self.lock_state();
                st.subscribers.push(h);
                st.imports.push((name.to_owned(), schema));
                Ok(())
            }
            Ok(None) => {
                topic.set_external_publisher(&self.key, None)?;
                log::debug!("{}: the broker does not subscribe topic '{name}'", self.key);
                Ok(())
            }
            Err(e) => {
                topic.set_external_publisher(&self.key, None)?;
                Err(e)
            }
        }
    }

    /// topic_imports を読み直し、まだ見ていない名前の Topic を取り込む (§16.10)。CoreBroker のロックを取るので、
    /// プラグインのスレッドでなく、読み直し用のスレッドで呼ぶ
    fn reimport(self: &Arc<Self>, core_broker: &CoreBrokerPtr) {
        let _one = self.reimporting.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_closed() {
            return;
        }
        let mut cb = match core_broker.lock_mut() {
            Ok(cb) => cb,
            Err(e) => {
                log::error!("{}: reading the topics to import again failed. {e:#}", self.key);
                return;
            }
        };
        if self.is_closed() {
            return;
        }
        log::debug!("{}: the topics to import have changed; reading them again", self.key);
        self.import_topics(cb.worker_mut());
    }

    /// 出すのと取り込むのをやめる (§16.4 の止める)。server_stop の前に呼ぶ
    pub(crate) fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let st = std::mem::take(&mut *self.lock_state());
        for (_, p) in st.published {
            if let Some(w) = p.writer {
                w.handle.close();
            }
        }
        for s in st.subscribers {
            s.close();
        }
    }
}

/// topic_publish・topic_subscribe に渡す Topic の JSON (§16.2)
fn topic_info(name: &str, schema: Option<&TypeSchema>) -> JuizResult<TopicInfo> {
    let (namespace, short_name) = split_namespace(name);
    Ok(TopicInfo {
        name: name.to_owned(),
        namespace,
        short_name,
        schema: schema.map(serde_json::to_value).transpose()?,
    })
}

/// 取り込んだ値を Topic に push する (§16.4 の取り込むの 3)
fn deliver(topic: &TopicPtr, key: &str, encoding: u32, bytes: &[u8], desc: &[u8]) -> i64 {
    let capsule = match encoding {
        TOPIC_ENCODING_MSGPACK => match rmp_serde::from_slice::<Value>(bytes) {
            Ok(v) => CapsulePtr::from(v),
            Err(e) => {
                log::debug!("{key}: topic '{}': the value is not readable MessagePack ({e})", topic.name());
                return JUIZ_BROKER_HOST_REFUSED;
            }
        },
        // 本体 (§16.11)。説明どおりに画像 (や数の配列) を作る。共有メモリの本体は受け付けない
        TOPIC_ENCODING_BODY => match serde_json::from_slice::<BodyDesc>(desc)
            .map_err(|e| format!("the body description is not valid ({e})"))
            .and_then(|d| if d.shm().is_some() { Err("the body is in shared memory".to_owned()) } else { Ok(d) })
            .and_then(|d| capsule_from_body_bytes(&d, bytes).map_err(|e| format!("{e:#}")))
        {
            Ok(c) => CapsulePtr::from(c),
            Err(e) => {
                log::debug!("{key}: topic '{}': the body is not readable. {e}", topic.name());
                return JUIZ_BROKER_HOST_REFUSED;
            }
        },
        _ => {
            log::debug!("{key}: topic '{}': encoding {encoding} is not supported", topic.name());
            return JUIZ_BROKER_HOST_REFUSED;
        }
    };
    if let Err(e) = topic.push_from_external(capsule, key) {
        log::debug!("{key}: topic '{}': pushing an imported value failed. {e:#}", topic.name());
    }
    JUIZ_OK
}

impl TopicPort for CabiTopicPort {
    fn key(&self) -> &str {
        &self.key
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn on_publish(&self, topic: &TopicPtr, schema: Option<&TypeSchema>) {
        if self.is_closed() {
            return;
        }
        let name = topic.name().to_owned();
        let mut st = self.lock_state();
        if let Some(p) = st.published.get_mut(&name) {
            // 呼ぶのは Topic ごとに 1 回。型の無い呼び出しの後に型付きの Process が来たときだけ呼び直す
            if p.typed || schema.is_none() {
                return;
            }
            if let Some(w) = p.writer.take() {
                let _ = topic.remove_external_writer(&self.key);
                w.handle.close();
            }
        }
        let typed = schema.is_some();
        let writer = match topic_info(&name, schema) {
            Ok(info) => {
                let server = self.server.lock().unwrap_or_else(|e| e.into_inner());
                match server.as_ref().map(|s| s.topic_publish(&info)) {
                    Some(Ok(Some(handle))) => Some(Arc::new(CabiTopicWriter {
                        key: self.key.clone(),
                        bodies: server.as_ref().is_some_and(|s| s.topic_accepts_bodies()),
                        handle,
                        closed: self.closed.clone(),
                        warned: AtomicBool::new(false),
                        skipped_kind: AtomicBool::new(false),
                    })),
                    Some(Ok(None)) | None => None,
                    Some(Err(e)) => {
                        log::error!("{}: topic '{name}' is not published. {e:#}", self.key);
                        None
                    }
                }
            }
            Err(e) => {
                log::error!("{}: topic '{name}' is not published. {e:#}", self.key);
                None
            }
        };
        if let Some(w) = writer.as_ref() {
            match topic.add_external_writer(w.clone()) {
                Ok(()) => log::info!("{}: topic '{name}' is published", self.key),
                Err(e) => log::error!("{}: topic '{name}': {e:#}", self.key),
            }
        }
        st.published.insert(name, Published { typed, writer });
    }

    fn imported_types(&self) -> Vec<(String, TypeSchema)> {
        self.lock_state()
            .imports
            .iter()
            .filter_map(|(n, s)| s.clone().map(|s| (n.clone(), s)))
            .collect()
    }
}

/// Topic に足す、juiz の外へ書く口 (topic_write)
struct CabiTopicWriter {
    key: String,
    handle: TopicPublisherHandle,
    /// プラグインが本体 (画像、§16.11) を受け取るか
    bodies: bool,
    /// 口 (ブローカー) が止まったか
    closed: Arc<AtomicBool>,
    /// 書くのに失敗したことを warn で出したか (最初の 1 回だけ warn、以後は debug、§16.4 の出すの 3)
    warned: AtomicBool,
    /// Value でない値を飛ばしたことを出したか (Topic ごとに 1 回、§16.3)
    skipped_kind: AtomicBool,
}

impl ExternalTopicWriter for CabiTopicWriter {
    fn key(&self) -> &str {
        &self.key
    }

    fn write(&self, topic: &str, value: &CapsulePtr) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        // 画像は本体 (§16.11) で、複製せずに渡す。プラグインが受け取らなければ渡さない
        if value.is_image().unwrap_or(false) {
            if !self.bodies {
                if !self.skipped_kind.swap(true, Ordering::SeqCst) {
                    log::debug!("{}: topic '{topic}': the broker does not take images; images are not written outside juiz", self.key);
                }
                return;
            }
            return self.write_body(topic, value);
        }
        // Native は渡さない (§16.3)
        if !value.is_value().unwrap_or(false) {
            if !self.skipped_kind.swap(true, Ordering::SeqCst) {
                log::debug!("{}: topic '{topic}': only values and images (not native values) are written outside juiz", self.key);
            }
            return;
        }
        let bytes = match value.lock_as_value(rmp_serde::to_vec) {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return self.failed(topic, &format!("the value can not be MessagePack ({e})")),
            Err(e) => return self.failed(topic, &format!("{e:#}")),
        };
        if let Err(f) = self.handle.write(TOPIC_ENCODING_MSGPACK, &bytes) {
            self.failed(topic, &f.message);
        }
    }
}

impl CabiTopicWriter {
    fn write_body(&self, topic: &str, value: &CapsulePtr) {
        let body = match SharedBody::from_capsule(value) {
            Ok(Some(b)) => b,
            Ok(None) => return self.failed(topic, "the image has no body"),
            Err(e) => return self.failed(topic, &format!("{e:#}")),
        };
        let desc = match serde_json::to_vec(&body.desc) {
            Ok(d) => d,
            Err(e) => return self.failed(topic, &e.to_string()),
        };
        match body.with_bytes(|bytes| self.handle.write_body(&desc, bytes)) {
            Ok(Ok(())) => {}
            Ok(Err(f)) => self.failed(topic, &f.message),
            Err(e) => self.failed(topic, &format!("{e:#}")),
        }
    }

    /// 書けなくても Topic の push はエラーにしない。最初の 1 回は warn、以後は debug (#301 と同じ考え)
    fn failed(&self, topic: &str, message: &str) {
        if self.warned.swap(true, Ordering::SeqCst) {
            log::debug!("{}: writing topic '{topic}' failed. {message}", self.key);
        } else {
            log::warn!("{}: writing topic '{topic}' failed. {message}. Later failures are logged at debug level.", self.key);
        }
    }
}

/// プラグインの「取り込む Topic の一覧が変わった」(topic_imports_changed、§16.10) の受け口。
/// 知らせはプラグインのスレッドから来るので、読み直しは別のスレッドでする。口 (CabiTopicPort) ができる前に
/// 来た知らせは覚えておき、口ができたときに読み直す (起動の取り込みと知らせの間で取りこぼさないため)
#[derive(Default)]
pub(crate) struct ImportsWatch {
    state: Mutex<WatchState>,
}

#[derive(Default)]
struct WatchState {
    port: Option<(Arc<CabiTopicPort>, CoreBrokerPtr)>,
    /// 口ができる前に知らせが来た
    pending: bool,
}

impl ImportsWatch {
    fn lock(&self) -> std::sync::MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// プラグインからの知らせ。すぐに戻る
    pub(crate) fn changed(&self) {
        let mut st = self.lock();
        match st.port.as_ref() {
            Some((port, cb)) => spawn_reimport(port.clone(), cb.clone()),
            None => st.pending = true,
        }
    }

    /// 口ができた。それより前に知らせが来ていたら読み直す
    pub(crate) fn attach(&self, port: Arc<CabiTopicPort>, core_broker: CoreBrokerPtr) {
        let mut st = self.lock();
        if std::mem::take(&mut st.pending) {
            spawn_reimport(port.clone(), core_broker.clone());
        }
        st.port = Some((port, core_broker));
    }

    /// 止める (CabiBroker::stop)。以後の知らせは何もしない。CoreBroker への参照を外す
    pub(crate) fn detach(&self) {
        let mut st = self.lock();
        st.port = None;
        st.pending = false;
    }
}

fn spawn_reimport(port: Arc<CabiTopicPort>, core_broker: CoreBrokerPtr) {
    let key = port.key.clone();
    let r = std::thread::Builder::new()
        .name("broker_topic_reimport".to_owned())
        .spawn(move || port.reimport(&core_broker));
    if let Err(e) = r {
        log::error!("{key}: can not start a thread to read the topics to import again. {e}");
    }
}
