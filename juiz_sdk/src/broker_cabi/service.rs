//! Process の口のプラグイン側 (docs/spec/broker-plugin-abi.md §17、ROS 2 ブローカー Step 8、issue #673)
//!
//! juiz の外 (ROS 2 など) のミドルウェアの「要求を送って応答を待つ」仕組み (service) と juiz の Process をつなぐ口。
//! プラグインを書く人は [`super::ServerHandle`] の `SERVICES`・`service_imports`・`service_open`・`service_export` を
//! 実装する。引数と戻り値は MessagePack のバイト列のまま渡す (§17.3)。型参照は JSON のまま渡す。

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde::{Deserialize, Serialize};

use super::*;

fn empty_string_is_default() -> String {
    String::new()
}

/// 引数 1 つ (§17.2)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceArgument {
    pub name: String,
    /// 型参照 (datatype.md §6 の形の JSON)。型の無い引数なら None
    #[serde(default)]
    pub schema: Option<serde_json::Value>,
    /// 既定値 (省略時は null)
    #[serde(default)]
    pub default: serde_json::Value,
    #[serde(default = "empty_string_is_default")]
    pub description: String,
}

/// 取り込むサービス 1 つ (`service_imports` の一覧の要素、`service_open` の service_json、§17.2)。
/// ホストはこれを Process として作る
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceDecl {
    /// 作る Process の完全な名前 (ネームスペース付き)
    pub name: String,
    /// 作る Process の型の名前
    pub type_name: String,
    #[serde(default = "empty_string_is_default")]
    pub description: String,
    #[serde(default)]
    pub arguments: Vec<ServiceArgument>,
    /// 戻り値の型参照。型の無い戻り値なら None
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
}

/// `service_export` に渡る Process (§17.2 の process_json)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessInfo {
    /// Process の完全な名前 (ネームスペース付き)
    pub name: String,
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub short_name: String,
    pub type_name: String,
    /// Process の ID
    #[serde(default)]
    pub identifier: String,
    /// `process` か `container_process`
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub arguments: Vec<ServiceArgument>,
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
}

/// 取り込んだサービスを呼ぶ口。落とすと service_close
pub trait ServiceClient: Send + Sync {
    /// 引数の辞書 (MessagePack) で外のサービスを呼び、戻り値 (MessagePack) を返す。応答を待ってよい。並行に呼ばれてよい。
    /// 相手が見つからなければ [`BrokerError::unavailable`]、待ち時間切れは [`BrokerError::timeout`]
    fn call(&self, args: &[u8]) -> Result<Vec<u8>, BrokerError>;
}

/// 外のサービスとして出している Process。落とすと service_unexport。
/// Drop は、処理中の [`ServiceHandler::call`] が戻るのを待ち、以後 call を呼ばないようにしてから戻ること (§17.5)
pub trait ServiceExport: Send {}

/// 出した Process の呼び出し口 (ホストが用意したもの)。service_unexport が戻るまで (= ServiceExport を落とすまで) 使える
#[derive(Clone, Copy)]
pub struct ServiceHandler {
    raw: *const JuizServiceHandler,
}

// SAFETY: ホストは call をどのスレッドから (並行に) 呼んでもよいように作る。表は service_unexport が戻るまで有効 (§17.5)
unsafe impl Send for ServiceHandler {}
unsafe impl Sync for ServiceHandler {}

impl ServiceHandler {
    /// # Safety
    /// raw は service_unexport が戻るまで有効でなければならない
    pub unsafe fn from_raw(raw: *const JuizServiceHandler) -> Result<Self, BrokerError> {
        let Some(h) = raw.as_ref() else {
            return Err(BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, "handler is null"));
        };
        if h.abi_version < 1 || (h.struct_size as usize) < std::mem::size_of::<JuizServiceHandler>() {
            return Err(BrokerError::error(format!(
                "the service handler (ABI {}, {} bytes) is not supported",
                h.abi_version, h.struct_size
            )));
        }
        if h.call.is_none() {
            return Err(BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, "handler.call is null"));
        }
        Ok(ServiceHandler { raw })
    }

    /// Process を呼ぶ。args は引数の辞書 (MessagePack)。戻り値 (MessagePack) を返す。Process の実行が終わるまで戻らないので、
    /// ブロックしてよいスレッドから呼ぶこと。Process が失敗したら `JUIZ_BROKER_HOST_REFUSED` とホストの文
    pub fn call(&self, args: &[u8]) -> Result<Vec<u8>, BrokerError> {
        // SAFETY: from_raw で確かめた。service_unexport まで有効
        let h = unsafe { &*self.raw };
        let call = h.call.expect("checked in from_raw");
        let (code, out, error) = collect_two(|out, err| call(h.ctx, JuizBytes::from_slice(args), out, err));
        if code < 0 {
            let message = error
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_else(|| format!("the host returned {code} ({})", error_code_name(code)));
            return Err(BrokerError::with_code(code, message));
        }
        Ok(out.unwrap_or_else(|| NIL.to_vec()))
    }
}

/// MessagePack の nil (戻り値を書かなかったとき、§17.3)
pub(crate) const NIL: &[u8] = &[0xc0];

/// 2 つの sink (out と error) を用意して f を呼ぶ
pub(crate) fn collect_two<R>(
    f: impl FnOnce(*const JuizBytesSink, *const JuizBytesSink) -> R,
) -> (R, Option<Vec<u8>>, Option<Vec<u8>>) {
    extern "C" fn write(ctx: *mut c_void, bytes: JuizBytes) {
        // SAFETY: ctx は下の Option<Vec<u8>> を指し、f の間だけ呼ばれる
        let slot = unsafe { &mut *(ctx as *mut Option<Vec<u8>>) };
        // SAFETY: 書き手は bytes を呼び出しの間有効に保つ
        if let Some(b) = unsafe { bytes.as_slice() } {
            *slot = Some(b.to_vec());
        }
    }
    let mut out: Option<Vec<u8>> = None;
    let mut error: Option<Vec<u8>> = None;
    let out_sink = JuizBytesSink { ctx: &mut out as *mut Option<Vec<u8>> as *mut c_void, write: Some(write) };
    let err_sink = JuizBytesSink { ctx: &mut error as *mut Option<Vec<u8>> as *mut c_void, write: Some(write) };
    let r = f(&out_sink, &err_sink);
    (r, out, error)
}

fn read_json<T: serde::de::DeserializeOwned>(json: JuizBytes, what: &str) -> Result<T, BrokerError> {
    // SAFETY: ホストは json を呼び出しの間有効に保つ
    let bytes = unsafe { json.as_slice() }.ok_or_else(|| BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""))?;
    serde_json::from_slice(bytes).map_err(|e| BrokerError::error(format!("the {what} JSON is not valid ({e})")))
}

fn no_service_port<T: BrokerPlugin>() -> BrokerError {
    BrokerError::error(format!("the {} broker has no service port", T::TYPE_NAME))
}

/// export_broker_plugin! が表に入れる Process の口の 6 つの関数 (§17.1)
pub mod glue {
    use super::*;

    /// client のハンドル (Box::into_raw した Box<Box<dyn ServiceClient>>)
    type ClientBox = Box<dyn ServiceClient>;
    type ExportBox = Box<dyn ServiceExport>;

    fn server_of<'a, T: BrokerPlugin>(server: *mut c_void) -> Result<&'a T::Server, BrokerError> {
        if !<T::Server as ServerHandle>::SERVICES {
            return Err(no_service_port::<T>());
        }
        // SAFETY: server は server_start が作ったもので、server_stop まで有効
        unsafe { (server as *const T::Server).as_ref() }.ok_or_else(|| BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""))
    }

    pub extern "C" fn service_imports<T: BrokerPlugin>(
        server: *mut c_void,
        out: *const JuizBytesSink,
        error: *const JuizBytesSink,
    ) -> i64 {
        guarded(error, || {
            let server = server_of::<T>(server)?;
            let list = server.service_imports()?;
            let bytes = serde_json::to_vec(&list).map_err(|e| BrokerError::error(e.to_string()))?;
            write_sink(out, &bytes);
            Ok(())
        })
    }

    pub extern "C" fn service_open<T: BrokerPlugin>(
        server: *mut c_void,
        service_json: JuizBytes,
        client: *mut *mut c_void,
        error: *const JuizBytesSink,
    ) -> i64 {
        guarded(error, || {
            let server = server_of::<T>(server)?;
            if client.is_null() {
                return Err(BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""));
            }
            let decl: ServiceDecl = read_json(service_json, "service")?;
            let handle = match server.service_open(decl)? {
                Some(c) => Box::into_raw(Box::new(c)) as *mut c_void,
                None => std::ptr::null_mut(),
            };
            // SAFETY: client は null でないことを確かめた
            unsafe { *client = handle };
            Ok(())
        })
    }

    pub extern "C" fn service_call(
        client: *mut c_void,
        args: JuizBytes,
        out: *const JuizBytesSink,
        error: *const JuizBytesSink,
    ) -> i64 {
        guarded(error, || {
            let null = || BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, "");
            // SAFETY: client は service_open が作ったもので、service_close まで有効。& で使うので並行に呼べる
            let c = unsafe { (client as *const ClientBox).as_ref() }.ok_or_else(null)?;
            // SAFETY: ホストは args を呼び出しの間有効に保つ
            let args = unsafe { args.as_slice() }.ok_or_else(null)?;
            let reply = c.call(args)?;
            write_sink(out, &reply);
            Ok(())
        })
    }

    pub extern "C" fn service_close(client: *mut c_void) {
        if client.is_null() {
            return;
        }
        let r = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: client は service_open が Box::into_raw で作ったもので、ホストは 1 回だけ渡す
            drop(unsafe { Box::from_raw(client as *mut ClientBox) });
        }));
        if let Err(p) = r {
            let m = panic_message(p.as_ref());
            let _ = catch_unwind(AssertUnwindSafe(move || drop(p)));
            let _ = catch_unwind(|| log::error!("service_close {m}"));
        }
    }

    pub extern "C" fn service_export<T: BrokerPlugin>(
        server: *mut c_void,
        process_json: JuizBytes,
        handler: *const JuizServiceHandler,
        service: *mut *mut c_void,
        error: *const JuizBytesSink,
    ) -> i64 {
        guarded(error, || {
            let server = server_of::<T>(server)?;
            if service.is_null() {
                return Err(BrokerError::with_code(JUIZ_BROKER_NULL_ARGUMENT, ""));
            }
            let process: ProcessInfo = read_json(process_json, "process")?;
            // SAFETY: ホストは handler を service_unexport が戻るまで有効に保つ (§17.5)
            let handler = unsafe { ServiceHandler::from_raw(handler)? };
            let handle = match server.service_export(process, handler)? {
                Some(e) => Box::into_raw(Box::new(e)) as *mut c_void,
                None => std::ptr::null_mut(),
            };
            // SAFETY: service は null でないことを確かめた
            unsafe { *service = handle };
            Ok(())
        })
    }

    pub extern "C" fn service_unexport(service: *mut c_void) {
        if service.is_null() {
            return;
        }
        let r = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: service は service_export が Box::into_raw で作ったもので、ホストは 1 回だけ渡す
            drop(unsafe { Box::from_raw(service as *mut ExportBox) });
        }));
        if let Err(p) = r {
            let m = panic_message(p.as_ref());
            let _ = catch_unwind(AssertUnwindSafe(move || drop(p)));
            let _ = catch_unwind(|| log::error!("service_unexport {m}"));
        }
    }
}
