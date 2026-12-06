//! プロセスの接続に関する機能パッケージ
//!

pub mod connection;
mod connection_manifest;
mod connection_profile;
mod connection_type;

pub mod destination_connection;
pub mod source_connection;

pub use connection::Connection;
pub use connection_manifest::ConnectionManifest;
pub use connection_profile::ConnectionProfile;
pub use connection_type::ConnectionType;
pub use destination_connection::DestinationConnection;
pub use source_connection::SourceConnection;
