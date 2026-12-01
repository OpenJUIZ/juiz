use crate::prelude::*;
use crate::telemetry::{self, ConnectionOperation, ConnectionSpanInfo};

use core::fmt::Debug;
use std::clone::Clone;

use juiz_sdk::{
    connection_identifier::ConnectionIdentifier,
    connections::{Connection, ConnectionManifest, ConnectionProfile},
};

#[derive(Debug, Clone)]
pub struct SourceConnectionImpl {
    profile: ConnectionProfile,
    source_process: ProcessPtr,
    /// span の名前と属性 (docs/spec/telemetry.md §6.3)。feature otel が無ければ大きさ 0
    span_info: ConnectionSpanInfo,
}

impl SourceConnectionImpl {
    pub fn new_from_manifest(
        connection_manifest: ConnectionManifest,
        source_process: ProcessPtr,
    ) -> Self {
        log::trace!("SourceConnectionImpl::new_from_manifest({connection_manifest}) called");
        let profile: ConnectionProfile = connection_manifest.into();
        SourceConnectionImpl {
            span_info: ConnectionSpanInfo::new(&profile),
            profile,
            source_process,
        }
    }
}

impl Connection for SourceConnectionImpl {
    fn identifier(&self) -> ConnectionIdentifier {
        self.profile.clone().into()
    }

    fn connection_type(&self) -> ConnectionType {
        self.profile.connection_type.clone()
    }

    fn profile(&self) -> ConnectionProfile {
        self.profile.clone()
    }
}

impl SourceConnection for SourceConnectionImpl {
    fn is_source_updated(&self) -> JuizResult<bool> {
        self.source_process.lock()?.is_updated()
    }

    fn invoke_source(&mut self) -> JuizResult<CapsulePtr> {
        self.source_process.lock()?.invoke()
    }

    fn pull(&self) -> JuizResult<CapsulePtr> {
        log::trace!("SourceConnectionImpl({}).pull() called", self.identifier());
        // 上流の invoke はこの span の子になる (docs/spec/telemetry.md §6.3)
        let span = telemetry::connection_span(&self.span_info, ConnectionOperation::Pull);
        let output = self.source_process.lock().and_then(|p| p.invoke());
        span.record(&output);
        let output = output?;
        // case があれば、上流の結果に下流の側で当てはめる。上流の memo はそのまま (§10.2)
        Ok(match self.profile.case.as_deref() {
            Some(case) => {
                let was_none = output.is_none_marked();
                let v = super::case::select_case(case, output, &self.identifier().to_string());
                if v.is_none_marked() && !was_none {
                    span.case_unmatched();
                }
                v
            }
            None => output,
        })
    }
}
