//! qmp ブローカーのサーバー (broker-plugin-abi.md §5.3)
//!
//! QUIC の接続ごとに双方向ストリームを受け、ストリームの中身 (要求のフレーム) を読み口にしてホストに渡す
//! (ホストが要求を処理する)。ホストの書く応答のフレームを同じストリームに書いて閉じる。
//! 非同期の処理はこのブローカーが持つ tokio のランタイムでし、ホストの handle は blocking のスレッドから呼ぶ。

use std::io::BufReader;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use juiz_sdk::broker_cabi::{BrokerError, ServerHandle, ServerHost, JUIZ_BROKER_FRAME_ERROR};
use juiz_sdk::log;
use quinn::{Connection, Endpoint, Incoming, ServerConfig};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use serde_json::Value;

use crate::{host_port_string, idle_timeout, install_crypto_provider, BlockingRecv, BlockingSend, DEFAULT_PORT, READ_BUFFER_BYTES};

/// 止めるときに、ランタイムの後片付けを待つ上限
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);

/// 待ち受け中のサーバー
pub struct Server {
    rt: Option<tokio::runtime::Runtime>,
    endpoint: Endpoint,
    state: Arc<State>,
}

/// 受け取りのタスクとホストの handle を呼んでいるスレッドで分け合うもの
#[derive(Default)]
struct State {
    /// 止める途中。新しいストリームをホストに渡さない
    stopping: AtomicBool,
    /// handle を呼んでいる数
    inflight: Mutex<usize>,
    idle: Condvar,
}

impl State {
    /// handle を呼び始める。止める途中なら false
    fn enter(&self) -> bool {
        *self.inflight.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        if self.stopping.load(Ordering::SeqCst) {
            self.leave();
            return false;
        }
        true
    }

    fn leave(&self) {
        let mut n = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        *n -= 1;
        if *n == 0 {
            self.idle.notify_all();
        }
    }

    /// 止める途中にして、handle がすべて戻るまで待つ
    fn stop_and_wait(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let mut n = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        while *n > 0 {
            n = self.idle.wait(n).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// listen するホストとポート
fn host_and_port(manifest: &Value) -> Result<(String, u16), BrokerError> {
    let host = manifest.get("host").and_then(|v| v.as_str()).unwrap_or("0.0.0.0").to_owned();
    let port = match manifest.get("port") {
        None | Some(Value::Null) => DEFAULT_PORT,
        Some(p) => p
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| BrokerError::error(format!("invalid qmp broker port {p}")))?,
    };
    Ok((host, port))
}

/// 自己署名の証明書でサーバーの設定を作る
fn configure_server(idle_timeout: Option<u64>) -> Result<ServerConfig, BrokerError> {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])
        .map_err(|e| BrokerError::error(format!("generating a certificate failed. {e}")))?;
    let cert_der = CertificateDer::from(cert.cert);
    let priv_key = PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());
    let mut server_config = ServerConfig::with_single_cert(vec![cert_der], priv_key.into())
        .map_err(|e| BrokerError::error(format!("configuring the qmp server failed. {e}")))?;
    let transport_config = Arc::get_mut(&mut server_config.transport).expect("not shared yet");
    transport_config.max_concurrent_uni_streams(0_u8.into());
    match idle_timeout {
        None => {
            transport_config.max_idle_timeout(None);
        }
        Some(secs) => {
            let t = Duration::from_secs(secs)
                .try_into()
                .map_err(|e| BrokerError::error(format!("idle_timeout {secs} is too large. {e}")))?;
            transport_config.max_idle_timeout(Some(t));
        }
    }
    Ok(server_config)
}

/// 待ち受けを始める。実際の住所 (0.0.0.0 は 127.0.0.1) と一緒に返す。
/// ポートが使用中なら `JUIZ_BROKER_ADDR_IN_USE` を返し、番号の取り直しはホストに任せる (app-package.md §16)
pub(crate) fn start(manifest: &Value, host: ServerHost) -> Result<(Server, String), BrokerError> {
    log::info!("qmp_broker: start(manifest='{manifest}')");
    install_crypto_provider();
    let (bind_host, port) = host_and_port(manifest)?;
    let address = host_port_string(&bind_host, port);
    let addr: SocketAddr = address
        .parse()
        .map_err(|e| BrokerError::error(format!("invalid qmp broker address '{address}'. {e}")))?;
    let config = configure_server(idle_timeout(manifest)?)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("qmp_broker")
        .build()
        .map_err(|e| BrokerError::error(format!("can not start a tokio runtime. {e}")))?;
    // quinn は今のランタイムでソケットを駆動するので、その中で作る
    let endpoint = {
        let _guard = rt.enter();
        Endpoint::server(config, addr).map_err(|e| {
            let m = format!("can not listen on {address}. {e}");
            if e.kind() == std::io::ErrorKind::AddrInUse {
                log::debug!("qmp_broker: {m}");
                BrokerError::addr_in_use(m)
            } else {
                BrokerError::from(e).context(format!("can not listen on {address}"))
            }
        })?
    };
    let local = endpoint.local_addr()?;
    let name_host = if local.ip().is_unspecified() { "127.0.0.1".to_owned() } else { local.ip().to_string() };
    let state = Arc::new(State::default());
    rt.spawn(run_server(endpoint.clone(), host, state.clone()));
    let name = host_port_string(&name_host, local.port());
    log::info!("qmp_broker: listening on {local}");
    Ok((Server { rt: Some(rt), endpoint, state }, name))
}

/// 接続を受け続ける。endpoint を閉じると終わる
async fn run_server(endpoint: Endpoint, host: ServerHost, state: Arc<State>) {
    while let Some(incoming) = endpoint.accept().await {
        tokio::spawn(handle_incoming(incoming, host, state.clone()));
    }
    log::debug!("qmp_broker: stopped accepting connections");
}

async fn handle_incoming(incoming: Incoming, host: ServerHost, state: Arc<State>) {
    match incoming.await {
        Ok(conn) => handle_connection(conn, host, state).await,
        Err(e) => log::error!("qmp_broker: accepting a connection failed. {e}"),
    }
}

/// 相手が閉じた・居なくなったことによる切断かどうか。
/// CLI は応答を受け取るとすぐ終わるので、閉じ方によっては TimedOut (アイドルタイムアウト) や
/// Reset になる。これらは正常な切断として扱い、ERROR にはしない (#276)
fn is_peer_gone(e: &quinn::ConnectionError) -> bool {
    use quinn::ConnectionError::*;
    matches!(e, ApplicationClosed(_) | ConnectionClosed(_) | TimedOut | Reset | LocallyClosed)
}

async fn handle_connection(conn: Connection, host: ServerHost, state: Arc<State>) {
    let peer = conn.remote_address();
    log::trace!("qmp_broker: connection from {peer}");
    loop {
        match conn.accept_bi().await {
            Err(e) if is_peer_gone(&e) => {
                log::info!("qmp_broker: connection from {peer} closed. {e}");
                return;
            }
            Err(e) => {
                log::error!("qmp_broker: accepting a stream from {peer} failed. {e}");
                return;
            }
            Ok((send, recv)) => {
                if !state.enter() {
                    return;
                }
                // ホストの handle は Process の実行が終わるまで戻らないので、blocking のスレッドで呼ぶ。
                // ストリームごとに並行に処理する (ホストは同時にいくつ handle を呼んでもよい、§5.3)。
                // 失敗してもそのストリームだけを捨て、接続は保つ (接続を閉じると同じ BrokerProxy からの
                // 以後の呼び出しがすべて失敗する)
                let state = state.clone();
                tokio::task::spawn_blocking(move || {
                    serve_stream(send, recv, host, peer);
                    state.leave();
                });
            }
        }
    }
}

/// 1 つのストリームで、要求のフレームをホストに読ませて処理させ、応答のフレームを書く
fn serve_stream(send: quinn::SendStream, recv: quinn::RecvStream, host: ServerHost, peer: SocketAddr) {
    let mut reader = BufReader::with_capacity(READ_BUFFER_BYTES, BlockingRecv(recv));
    let r = host.handle(&peer.to_string(), &mut reader, None, move |frame| {
        let mut writer = BlockingSend(send);
        frame.write_to(&mut writer)?;
        writer.finish()
    });
    match r {
        Ok(()) => {}
        // 要求が読めなかった。ホストがエラー応答を送り、理由を log に出している
        Err(e) if e.code() == JUIZ_BROKER_FRAME_ERROR => log::debug!("qmp_broker: a stream from {peer}: {e}"),
        Err(e) => log::error!("qmp_broker: a stream from {peer} failed. {e}"),
    }
}

impl ServerHandle for Server {
    fn stop(mut self) {
        // 新しい要求を渡すのをやめ、処理中の handle がすべて戻るまで待つ (§5.3)
        self.state.stop_and_wait();
        self.endpoint.close(quinn::VarInt::from_u32(0), b"stop");
        // ランタイムはホストのランタイムの中では捨てられないので、別スレッドで捨てる
        if let Some(rt) = self.rt.take() {
            let _ = std::thread::spawn(move || rt.shutdown_timeout(SHUTDOWN_WAIT)).join();
        }
        log::debug!("qmp_broker: stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quinn::ConnectionError;
    use serde_json::json;

    #[test]
    fn peer_gone_errors_are_not_failures() {
        assert!(is_peer_gone(&ConnectionError::TimedOut));
        assert!(is_peer_gone(&ConnectionError::Reset));
        assert!(is_peer_gone(&ConnectionError::LocallyClosed));
        assert!(is_peer_gone(&ConnectionError::ApplicationClosed(quinn::ApplicationClose {
            error_code: quinn::VarInt::from_u32(0),
            reason: Default::default(),
        })));
    }

    #[test]
    fn other_errors_are_failures() {
        assert!(!is_peer_gone(&ConnectionError::VersionMismatch));
        assert!(!is_peer_gone(&ConnectionError::CidsExhausted));
    }

    #[test]
    fn default_host_and_port() {
        assert_eq!(host_and_port(&json!({})).unwrap(), ("0.0.0.0".to_owned(), 8080));
        assert_eq!(host_and_port(&json!({"host": "127.0.0.1", "port": 5000})).unwrap(), ("127.0.0.1".to_owned(), 5000));
        assert!(host_and_port(&json!({"port": 70000})).is_err());
    }
}
