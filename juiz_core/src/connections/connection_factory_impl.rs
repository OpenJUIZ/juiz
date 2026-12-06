use juiz_sdk::connections::ConnectionManifest;

use super::{ConnectionFactory, DestinationConnectionImpl, SourceConnectionImpl};
use crate::prelude::*;

pub struct ConnectionFactoryImpl {}

impl ConnectionFactoryImpl {
    pub fn new() -> Self {
        Self {}
    }
}

impl ConnectionFactory for ConnectionFactoryImpl {
    fn create_source_connection(
        &self,
        source_process: ProcessPtr,
        connection_manifest: ConnectionManifest,
    ) -> Box<dyn SourceConnection> {
        Box::new(SourceConnectionImpl::new_from_manifest(
            connection_manifest,
            source_process,
        ))
    }

    fn create_destination_connection(
        &self,
        destination_process: ProcessPtr,
        connection_manifest: ConnectionManifest,
    ) -> Box<dyn DestinationConnection> {
        Box::new(DestinationConnectionImpl::new_from_manifest(
            connection_manifest,
            destination_process,
        ))
    }
}
