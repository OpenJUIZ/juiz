use juiz_sdk::connections::{ConnectionProfile, ConnectionType};
use juiz_sdk::identifier::ConnectionIdentifier;

pub trait Connection {
    fn identifier(&self) -> ConnectionIdentifier;

    fn connection_type(&self) -> ConnectionType;

    fn profile(&self) -> ConnectionProfile;
}
