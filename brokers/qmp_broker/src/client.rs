//! qmp ブローカーのクライアント (broker-plugin-abi.md §5.4)
//!
//! 1 つの QUIC の接続を持ち、要求ごとに双方向ストリームを開く。ホストの書く要求のフレームを書いて閉じ、
//! 返ってきたストリームを読み口にしてホストに渡す。id の照合・エラー応答の扱い・max_frame_bytes を超える
//! 要求を送らないことは、ホストがする。

use std::io::BufReader;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use juiz_sdk::broker_cabi::{BrokerError, ClientHandle, FrameReceiver, FrameSource};
use juiz_sdk::log;
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig, Connection, Endpoint, TransportConfig};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde_json::Value;

use crate::{host_port_string, idle_timeout, install_crypto_provider, BlockingRecv, BlockingSend, DEFAULT_PORT, READ_BUFFER_BYTES};

/// サーバーへの接続を待つ時間
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// manifest に idle_timeout が無いときのアイドルタイムアウト (秒)
const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 30;
/// 使っていない間に接続を保つための送信間隔
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// 閉じる知らせをサーバーへ送り終えるまで待つ上限
const CLOSE_WAIT: Duration = Duration::from_secs(1);

/// qmp ブローカーのクライアント。同じ値で同時にいくつ request を呼んでもよい (ストリームが別になる)
pub struct Client {
    /// Drop で別スレッドへ移して捨てる (ほかの tokio のランタイムの中では捨てられないため)
    rt: Option<Arc<tokio::runtime::Runtime>>,
    endpoint: Endpoint,
    connection: Connection,
}

/// `<host>:<port>` (IPv6 は `[<addr>]:<port>`、ポートを省くと 8080) を繋ぎ先のアドレスにする。
/// ホスト名は名前解決し、IPv4 を優先する (localhost が ::1 と 127.0.0.1 の両方に解決される環境があるため)
fn resolve(name: &str) -> Result<SocketAddr, BrokerError> {
    // "host:port" (host は IPv6 の生のアドレスでない) ならポートが付いている
    let host_has_port = name
        .rsplit_once(':')
        .is_some_and(|(h, p)| !h.is_empty() && !h.contains(':') && p.parse::<u16>().is_ok());
    let with_port = if host_has_port || name.parse::<SocketAddr>().is_ok() {
        name.to_owned()
    } else {
        let host = name.trim_start_matches('[').trim_end_matches(']');
        host_port_string(host, DEFAULT_PORT)
    };
    let addrs: Vec<SocketAddr> = with_port
        .to_socket_addrs()
        .map_err(|e| BrokerError::unavailable(format!("can not resolve qmp broker address '{name}'. {e}")))?
        .collect();
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| addrs.first())
        .cloned()
        .ok_or_else(|| BrokerError::unavailable(format!("can not resolve qmp broker address '{name}'")))
}

impl Client {
    pub(crate) fn connect(manifest: &Value) -> Result<Self, BrokerError> {
        log::trace!("qmp_broker: connect('{manifest}')");
        install_crypto_provider();
        let name = manifest
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| BrokerError::error("the manifest has no 'name'"))?;
        let server_addr = resolve(name)?;
        let idle_timeout = idle_timeout(manifest)?;
        let rt = Arc::new(
            tokio::runtime::Runtime::new()
                .map_err(|e| BrokerError::error(format!("can not start a tokio runtime. {e}")))?,
        );
        // block_on はほかの tokio のランタイムの中からは呼べないので、別スレッドでつなぐ
        let rt2 = rt.clone();
        let (endpoint, connection) = std::thread::spawn(move || {
            rt2.block_on(async {
                let endpoint = make_client_endpoint(idle_timeout, &server_addr)?;
                // サーバーが居ないと QUIC のハンドシェイクは終わらないので、時間を区切る
                let connecting = endpoint
                    .connect(server_addr, "juiz_server")
                    .map_err(|e| BrokerError::unavailable(format!("can not connect to {server_addr}. {e}")))?;
                let connection = tokio::time::timeout(CONNECT_TIMEOUT, connecting)
                    .await
                    .map_err(|_| BrokerError::unavailable(format!("connecting to {server_addr} timed out")))?
                    .map_err(|e| BrokerError::unavailable(format!("can not connect to {server_addr}. {e}")))?;
                Ok::<_, BrokerError>((endpoint, connection))
            })
        })
        .join()
        .map_err(|_| BrokerError::error("connecting to the qmp broker panicked"))??;
        log::debug!("qmp_broker: connected to {}", connection.remote_address());
        Ok(Client { rt: Some(rt), endpoint, connection })
    }
}

impl ClientHandle for Client {
    fn request(&self, request: FrameSource<'_>, response: FrameReceiver<'_>) -> Result<(), BrokerError> {
        let (send, recv) = futures::executor::block_on(self.connection.open_bi())
            .map_err(|e| BrokerError::unavailable(format!("can not open a stream. {e}")))?;
        let mut writer = BlockingSend(send);
        request
            .write_to(&mut writer)
            .and_then(|_| writer.finish())
            .map_err(|e| e.context("sending the request failed"))?;
        let mut reader = BufReader::with_capacity(READ_BUFFER_BYTES, BlockingRecv(recv));
        response
            .receive(&mut reader, None)
            .map_err(|e| e.context("receiving the response failed"))
    }
}

impl Drop for Client {
    /// 接続を明示的に閉じる。閉じずに終わると、サーバー側はアイドルタイムアウトまで
    /// 接続を持ち続け、最後に TimedOut を受け取る (#276)
    fn drop(&mut self) {
        self.connection.close(quinn::VarInt::from_u32(0), b"bye");
        // 閉じる知らせは endpoint の駆動タスクが送るので、送り終えるまで待つ。
        // ほかの tokio のランタイムの中から呼ばれても block_on できるよう、別スレッドで待つ (connect と同じ)
        let (Some(rt), endpoint) = (self.rt.take(), self.endpoint.clone()) else {
            return;
        };
        let _ = std::thread::spawn(move || {
            rt.block_on(async {
                let _ = tokio::time::timeout(CLOSE_WAIT, endpoint.wait_idle()).await;
            })
        })
        .join();
    }
}

fn make_client_endpoint(idle_timeout: Option<u64>, server_addr: &SocketAddr) -> Result<Endpoint, BrokerError> {
    // 127.0.0.1 にバインドすると他のマシンのサーバーに届かないので、すべてのインターフェースを使う
    let bind_addr: SocketAddr = if server_addr.is_ipv4() {
        ([0, 0, 0, 0], 0).into()
    } else {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let mut endpoint = Endpoint::client(bind_addr)
        .map_err(|e| BrokerError::from(e).context("making a qmp client endpoint failed"))?;
    let mut transport_config = TransportConfig::default();
    // 指定が無ければ、相手が落ちたことに気づけるよう有限のアイドルタイムアウトにし、
    // 使っていない間もキープアライブで接続を保つ
    let secs = idle_timeout.unwrap_or(DEFAULT_IDLE_TIMEOUT_SECS);
    let t = Duration::from_secs(secs)
        .try_into()
        .map_err(|e| BrokerError::error(format!("idle_timeout {secs} is too large. {e}")))?;
    transport_config.max_idle_timeout(Some(t));
    transport_config.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL));

    let crypto = QuicClientConfig::try_from(
        rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(SkipServerVerification::new())
            .with_no_client_auth(),
    )
    .map_err(|e| BrokerError::error(format!("configuring the qmp client failed. {e}")))?;
    let mut client_config = ClientConfig::new(Arc::new(crypto));
    client_config.transport_config(Arc::new(transport_config));
    endpoint.set_default_client_config(client_config);
    Ok(endpoint)
}

/// どの証明書も受け入れる検証器 (サーバーは起動ごとに自己署名の証明書を作るため)。
/// 中間者攻撃を防げないので、信頼できるネットワークの中で使うこと
#[derive(Debug)]
struct SkipServerVerification(Arc<rustls::crypto::CryptoProvider>);

impl SkipServerVerification {
    fn new() -> Arc<Self> {
        Arc::new(Self(Arc::new(rustls::crypto::ring::default_provider())))
    }
}

impl rustls::client::danger::ServerCertVerifier for SkipServerVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn resolve_names() {
        assert_eq!(resolve("127.0.0.1:5000").unwrap().to_string(), "127.0.0.1:5000");
        assert_eq!(resolve("127.0.0.1").unwrap().to_string(), "127.0.0.1:8080");
        assert_eq!(resolve("localhost:5000").unwrap().to_string(), "127.0.0.1:5000");
        assert_eq!(resolve("[::1]:5000").unwrap().to_string(), "[::1]:5000");
    }
}
