//! QUIC (qmp) ブローカー
//!
//! 要求ごとに双方向ストリームを開き、要求のフレームを 1 つ書いて閉じ、応答のフレームを 1 つ読む。
//! フレームは IPC ブローカーと同じ生バイトの形式 (docs/spec/large-data.md §3、先頭は "JZF1") で、
//! 画像は PNG にせず画素をそのまま送る。0.0.x の MessagePack の qmp とは互換が無い。
//!
//! ブローカーのプラグインの C ABI (docs/spec/broker-plugin-abi.md、issue #660) で作る。フレームを作る・読む、
//! 自分宛ての ID の書き換え、`CRUDBroker` への振り分け、エラー応答、id の照合、ポートが使用中のときの扱い
//! (app-package.md §16) はホスト (juiz_core) がし、ここはフレームのバイト列を QUIC で運ぶことだけをする。
//! juiz_core には依存しない。ストリームの終わりがフレームの終わりなので、長さは付けない。
//!
//! - プラグインとして読ませる: feature `plugin` (既定オン) の cdylib が `broker_factory_cabi` を持つ。
//! - 組み込みにする: `juiz_core::register_builtin_cabi_broker(qmp_broker::broker_entry)` を
//!   System の setup() の前に呼ぶ (juiz_app の feature qmp-broker はこれをする)。

use std::io::{self, Read, Write};
use std::net::IpAddr;

use juiz_sdk::broker_cabi::{BrokerError, BrokerPlugin, ServerHost};
use serde_json::Value;

mod client;
mod server;

/// ブローカーの種類名
pub const TYPE_NAME: &str = "qmp";
/// conf にポートを書かないときのポート
pub const DEFAULT_PORT: u16 = 8080;

/// ストリームを読むときのバッファの大きさ。本体の大きな読み込みはバッファを通さずに直接読む
pub(crate) const READ_BUFFER_BYTES: usize = 64 * 1024;

/// qmp ブローカー。[`BrokerPlugin`] の実装
pub struct QmpBroker;

impl BrokerPlugin for QmpBroker {
    const TYPE_NAME: &'static str = TYPE_NAME;
    const DEFAULT_PORT: Option<u16> = Some(DEFAULT_PORT);
    type Server = server::Server;
    type Client = client::Client;

    fn start(manifest: Value, host: ServerHost) -> Result<(server::Server, String), BrokerError> {
        server::start(&manifest, host)
    }

    fn connect(manifest: Value) -> Result<client::Client, BrokerError> {
        client::Client::connect(&manifest)
    }
}

// 入口の表を返す関数。組み込みにするときは register_builtin_cabi_broker にこれを渡す
juiz_sdk::define_broker_entry!(QmpBroker, pub fn broker_entry);

/// プラグイン (libqmp_broker.so など) として読み込まれたときの入口 (broker-plugin-abi.md §3.1)。
/// feature plugin (既定オン) のときだけ置く。juiz_app は default-features = false で組み込むので、
/// ほかのブローカーの同じ名前の入口 (#[no_mangle]) と juiz の中でぶつからない (#491)
#[cfg(feature = "plugin")]
#[unsafe(no_mangle)]
pub extern "C" fn broker_factory_cabi() -> *const juiz_sdk::broker_cabi::JuizBrokerEntry {
    broker_entry()
}

/// IPv6 のアドレスは [] で囲む (broker-plugin-abi.md §5.3)
pub(crate) fn host_port_string(host: &str, port: u16) -> String {
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V6(_)) => format!("[{host}]:{port}"),
        _ => format!("{host}:{port}"),
    }
}

/// manifest の idle_timeout (秒)。書いていなければ None
pub(crate) fn idle_timeout(manifest: &Value) -> Result<Option<u64>, BrokerError> {
    match manifest.get("idle_timeout") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| BrokerError::error(format!("idle_timeout must be a non-negative integer ({v})"))),
    }
}

/// rustls の暗号の実装を ring にする。2 回目からは何もしない
pub(crate) fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// quinn の受信ストリームを std::io::Read として使う。
///
/// ホストは同期の Read / Write でフレームを読み書きするので、非同期の読み込みを block_on で待つ。
/// tokio の非同期タスクの中では使わない (spawn_blocking かふつうのスレッドで使う)。
/// read は受け取ったデータを渡されたバッファへ直接写すので、画像の本体はホストの最終的な領域へ読み込まれる。
pub(crate) struct BlockingRecv(pub quinn::RecvStream);

impl Read for BlockingRecv {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match futures::executor::block_on(self.0.read(buf)) {
            Ok(Some(n)) => Ok(n),
            Ok(None) => Ok(0),
            Err(e) => Err(e.into()),
        }
    }
}

/// quinn の送信ストリームを std::io::Write として使う (BlockingRecv と同じく block_on で待つ)
pub(crate) struct BlockingSend(pub quinn::SendStream);

impl Write for BlockingSend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        futures::executor::block_on(self.0.write(buf)).map_err(|e| e.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl BlockingSend {
    /// フレームを書き終えたことを相手に伝える
    pub(crate) fn finish(mut self) -> Result<(), BrokerError> {
        self.0
            .finish()
            .map_err(|e| BrokerError::unavailable(format!("finishing the stream failed. {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ipv6_is_bracketed() {
        assert_eq!(host_port_string("::1", 8080), "[::1]:8080");
        assert_eq!(host_port_string("127.0.0.1", 8080), "127.0.0.1:8080");
    }

    #[test]
    fn idle_timeout_values() {
        assert_eq!(idle_timeout(&json!({})).unwrap(), None);
        assert_eq!(idle_timeout(&json!({"idle_timeout": 3})).unwrap(), Some(3));
        assert!(idle_timeout(&json!({"idle_timeout": "x"})).is_err());
    }

    #[test]
    fn entry_has_the_type_name() {
        let entry = broker_entry();
        assert!(!entry.is_null());
        // SAFETY: 表は static
        let entry = unsafe { &*entry };
        assert_eq!(entry.abi_version, juiz_sdk::broker_cabi::BROKER_ABI_VERSION);
    }
}
