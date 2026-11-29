//! Topic の口のプラグイン側 (docs/spec/broker-plugin-abi.md §16、issue #667)
//!
//! juiz の外 (ROS 2 など) のミドルウェアの topic として Topic を出す・取り込むための口。
//! プラグインを書く人は [`super::ServerHandle`] の `TOPICS`・`topic_imports`・`topic_publish`・`topic_subscribe` を
//! 実装する。値は MessagePack のバイト列のまま渡す (§16.3)。グルーは juiz の型 (`TypeSchema` など) に依存せず、
//! 型参照は JSON のまま渡す。

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde::{Deserialize, Serialize};

use super::*;
use crate::frame::BodyDesc;

/// 取り込む Topic 1 つ (`topic_imports` の一覧の要素、§16.2)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicDecl {
    /// juiz の Topic の完全な名前 (ネームスペース付き)
    pub name: String,
    /// 型参照 (datatype.md §6 の形の JSON)。None なら型の無い Topic として取り込む
    pub schema: Option<serde_json::Value>,
}

/// `topic_publish`・`topic_subscribe` に渡る Topic (§16.2 の topic_json)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicInfo {
    /// Topic の完全な名前 (ネームスペース付き)
    pub name: String,
    /// name のネームスペース (無ければ空)
    #[serde(default)]
    pub namespace: String,
    /// name のネームスペースを除いた名前
    #[serde(default)]
    pub short_name: String,
    /// 型参照 (datatype.md §6 の形の JSON)。型が無ければ None
    #[serde(default)]
    pub schema: Option<serde_json::Value>,
}

/// 出している Topic。落とすと topic_unpublish
pub trait TopicPublisher: Send + Sync {
    /// 値 (MessagePack、§16.3) を 1 つ書く。相手が受け取るのを待たずに戻ること。並行に呼ばれてよい (§16.5)
    fn write(&self, value: &[u8]) -> Result<(), BrokerError>;

    /// 本体 (画像など、encoding 2、§16.11) を 1 つ書く。desc は本体の説明 (large-data.md §3.4)、body はその生バイト。
    /// ホストは [`ServerHandle::TOPIC_BODIES`] が true のときだけ呼ぶ。既定は断る
    fn write_body(&self, _desc: &BodyDesc, _body: &[u8]) -> Result<(), BrokerError> {
        Err(BrokerError::error("this topic does not take bodies (images)"))
    }
}

/// 取り込んでいる Topic。落とすと topic_unsubscribe。
/// Drop は、処理中の [`TopicSink::deliver`] が戻るのを待ち、以後 deliver を呼ばないようにしてから戻ること (§16.5)
pub trait TopicSubscriber: Send {}

/// 取り込んだ値の渡し先 (ホストが用意したもの)。topic_unsubscribe が戻るまで (= TopicSubscriber を落とすまで) 使える
#[derive(Clone, Copy)]
pub struct TopicSink {
    raw: *const JuizTopicSink,
}

// SAFETY: ホストは deliver をどのスレッドから呼んでもよいように作る。表は topic_unsubscribe が戻るまで有効 (§16.5)
unsafe impl Send for TopicSink {}
unsafe impl Sync for TopicSink {}

impl TopicSink {
    /// # Safety
    /// raw は topic_unsubscribe が戻るまで有効でなければならない
    pub unsafe fn from_raw(raw: *const JuizTopicSink) -> Result<Self, BrokerError> {
        let Some(s) = raw.as_ref() else {
            return Err(BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, "sink is null"));
        };
        if s.abi_version < 1 || (s.struct_size as usize) < std::mem::size_of::<JuizTopicSink>() {
            return Err(BrokerError::error(format!(
                "the topic sink (ABI {}, {} bytes) is not supported",
                s.abi_version, s.struct_size
            )));
        }
        if s.deliver.is_none() {
            return Err(BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, "sink.deliver is null"));
        }
        Ok(TopicSink { raw })
    }

    /// 値 (MessagePack、§16.3) を 1 つ juiz の Topic に push する。push (subscribe 側の Process の実行) が
    /// 終わるまで戻らないので、ブロックしてよいスレッドから呼ぶこと。1 つの取り込みでは 1 つのスレッドから順に呼ぶ。
    /// ホストが値を読めなければ `JUIZ_BROKER_HOST_REFUSED`
    pub fn deliver(&self, value: &[u8]) -> Result<(), BrokerError> {
        // SAFETY: from_raw で確かめた。topic_unsubscribe まで有効
        let s = unsafe { &*self.raw };
        let deliver = s.deliver.expect("checked in from_raw");
        let sample = JuizTopicSample::new(TOPIC_ENCODING_MSGPACK, value);
        let code = deliver(s.ctx, &sample);
        host_result(code)
    }

    /// 本体 (画像など、encoding 2、§16.11) を 1 つ juiz の Topic に push する。deliver と同じく push が終わるまで戻らない。
    /// ホストが本体を受け取れるのは、server_start の manifest に `"topic_encodings"` の 2 があるとき
    /// ([`super::host_accepts_topic_bodies`])。受け取れないホストは `JUIZ_BROKER_HOST_REFUSED` を返す
    pub fn deliver_body(&self, desc: &BodyDesc, body: &[u8]) -> Result<(), BrokerError> {
        // SAFETY: from_raw で確かめた。topic_unsubscribe まで有効
        let s = unsafe { &*self.raw };
        let deliver = s.deliver.expect("checked in from_raw");
        let desc = serde_json::to_vec(desc).map_err(|e| BrokerError::error(e.to_string()))?;
        let sample = JuizTopicSample::body(&desc, body);
        let code = deliver(s.ctx, &sample);
        host_result(code)
    }
}

fn host_result(code: i64) -> Result<(), BrokerError> {
    if code < 0 {
        return Err(BrokerError::with_code(
            code,
            format!("the host returned {code} ({})", error_code_name(code)),
        ));
    }
    Ok(())
}

fn read_topic_info(topic_json: JuizBytes) -> Result<TopicInfo, BrokerError> {
    // SAFETY: ホストは topic_json を呼び出しの間有効に保つ
    let bytes = unsafe { topic_json.as_slice() }.ok_or_else(|| BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""))?;
    serde_json::from_slice(bytes).map_err(|e| BrokerError::error(format!("the topic JSON is not valid ({e})")))
}

fn no_topic_port<T: BrokerPlugin>() -> BrokerError {
    BrokerError::error(format!("the {} broker has no topic port", T::TYPE_NAME))
}

/// export_broker_plugin! が表に入れる Topic の口の 6 つの関数 (§16.1)
pub mod glue {
    use super::*;
use crate::frame::BodyDesc;

    /// publisher のハンドル (Box::into_raw した Box<Box<dyn TopicPublisher>>)
    type PublisherBox = Box<dyn TopicPublisher>;
    type SubscriberBox = Box<dyn TopicSubscriber>;

    pub extern "C" fn topic_imports<T: BrokerPlugin>(
        server: *mut c_void,
        out: *const JuizBytesSink,
        error: *const JuizBytesSink,
    ) -> i64 {
        guarded(error, || {
            if !<T::Server as ServerHandle>::TOPICS {
                return Err(no_topic_port::<T>());
            }
            // SAFETY: server は server_start が作ったもので、server_stop まで有効
            let server = unsafe { (server as *const T::Server).as_ref() }
                .ok_or_else(|| BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""))?;
            let list = server.topic_imports()?;
            let bytes = serde_json::to_vec(&list).map_err(|e| BrokerError::error(e.to_string()))?;
            write_sink(out, &bytes);
            Ok(())
        })
    }

    pub extern "C" fn topic_publish<T: BrokerPlugin>(
        server: *mut c_void,
        topic_json: JuizBytes,
        publisher: *mut *mut c_void,
        error: *const JuizBytesSink,
    ) -> i64 {
        guarded(error, || {
            if !<T::Server as ServerHandle>::TOPICS {
                return Err(no_topic_port::<T>());
            }
            if publisher.is_null() {
                return Err(BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""));
            }
            // SAFETY: server は server_start が作ったもので、server_stop まで有効
            let server = unsafe { (server as *const T::Server).as_ref() }
                .ok_or_else(|| BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""))?;
            let topic = read_topic_info(topic_json)?;
            let handle = match server.topic_publish(topic)? {
                Some(p) => Box::into_raw(Box::new(p)) as *mut c_void,
                None => std::ptr::null_mut(),
            };
            // SAFETY: publisher は null でないことを確かめた
            unsafe { *publisher = handle };
            Ok(())
        })
    }

    pub extern "C" fn topic_write(
        publisher: *mut c_void,
        sample: *const JuizTopicSample,
        error: *const JuizBytesSink,
    ) -> i64 {
        guarded(error, || {
            let null = || BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, "");
            // SAFETY: publisher は topic_publish が作ったもので、topic_unpublish まで有効。& で使うので並行に呼べる
            let p = unsafe { (publisher as *const PublisherBox).as_ref() }.ok_or_else(null)?;
            // SAFETY: ホストは sample を呼び出しの間有効に保つ
            let sample = unsafe { sample.as_ref() }.ok_or_else(null)?;
            if (sample.struct_size as usize) < TOPIC_SAMPLE_BASE_SIZE {
                return Err(BrokerError::error(format!("the topic sample is {} bytes", sample.struct_size)));
            }
            // SAFETY: ホストは value を呼び出しの間有効に保つ
            let value = unsafe { sample.value.as_slice() }.ok_or_else(null)?;
            match sample.encoding {
                TOPIC_ENCODING_MSGPACK => p.write(value),
                TOPIC_ENCODING_BODY => {
                    // SAFETY: sample は struct_size バイト読める。body_desc は呼び出しの間有効
                    let desc = unsafe { JuizTopicSample::body_desc_bytes(sample) }
                        .ok_or_else(|| BrokerError::error("the topic sample has no body description"))?;
                    let desc: BodyDesc = serde_json::from_slice(desc)
                        .map_err(|e| BrokerError::error(format!("the body description is not valid ({e})")))?;
                    p.write_body(&desc, value)
                }
                e => Err(BrokerError::error(format!("the topic encoding {e} is not supported"))),
            }
        })
    }

    pub extern "C" fn topic_unpublish(publisher: *mut c_void) {
        if publisher.is_null() {
            return;
        }
        let r = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: publisher は topic_publish が Box::into_raw で作ったもので、ホストは 1 回だけ渡す
            drop(unsafe { Box::from_raw(publisher as *mut PublisherBox) });
        }));
        if let Err(p) = r {
            let m = panic_message(p.as_ref());
            let _ = catch_unwind(AssertUnwindSafe(move || drop(p)));
            let _ = catch_unwind(|| log::error!("topic_unpublish {m}"));
        }
    }

    pub extern "C" fn topic_subscribe<T: BrokerPlugin>(
        server: *mut c_void,
        topic_json: JuizBytes,
        sink: *const JuizTopicSink,
        subscriber: *mut *mut c_void,
        error: *const JuizBytesSink,
    ) -> i64 {
        guarded(error, || {
            if !<T::Server as ServerHandle>::TOPICS {
                return Err(no_topic_port::<T>());
            }
            if subscriber.is_null() {
                return Err(BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""));
            }
            // SAFETY: server は server_start が作ったもので、server_stop まで有効
            let server = unsafe { (server as *const T::Server).as_ref() }
                .ok_or_else(|| BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""))?;
            let topic = read_topic_info(topic_json)?;
            // SAFETY: ホストは sink を topic_unsubscribe が戻るまで有効に保つ (§16.5)
            let sink = unsafe { TopicSink::from_raw(sink)? };
            let handle = match server.topic_subscribe(topic, sink)? {
                Some(s) => Box::into_raw(Box::new(s)) as *mut c_void,
                None => std::ptr::null_mut(),
            };
            // SAFETY: subscriber は null でないことを確かめた
            unsafe { *subscriber = handle };
            Ok(())
        })
    }

    pub extern "C" fn topic_unsubscribe(subscriber: *mut c_void) {
        if subscriber.is_null() {
            return;
        }
        let r = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: subscriber は topic_subscribe が Box::into_raw で作ったもので、ホストは 1 回だけ渡す
            drop(unsafe { Box::from_raw(subscriber as *mut SubscriberBox) });
        }));
        if let Err(p) = r {
            let m = panic_message(p.as_ref());
            let _ = catch_unwind(AssertUnwindSafe(move || drop(p)));
            let _ = catch_unwind(|| log::error!("topic_unsubscribe {m}"));
        }
    }
}
