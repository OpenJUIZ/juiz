//! プロセスの接続に関する機能パッケージ
//!
//! 接続のトレイト (`Connection`・`SourceConnection`・`DestinationConnection`) は 0.12.0 から
//! juiz_core::connections にある (issue #753)。ここには manifest・profile・種類だけを置く。

mod connection_manifest;
mod connection_profile;
mod connection_type;

pub use connection_manifest::ConnectionManifest;
pub use connection_profile::ConnectionProfile;
pub use connection_type::ConnectionType;
