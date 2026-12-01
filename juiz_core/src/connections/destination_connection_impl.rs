use crate::prelude::*;
use crate::telemetry::{self, ConnectionOperation, ConnectionSpanInfo};
use juiz_sdk::{
    connection_identifier::ConnectionIdentifier,
    connections::{ConnectionManifest, ConnectionProfile, ConnectionType},
};

use core::fmt::Debug;
use std::clone::Clone;
use std::sync::OnceLock;

use juiz_sdk::connections::{Connection, DestinationConnection};

#[derive(Clone, Debug)]
pub struct DestinationConnectionImpl {
    profile: ConnectionProfile,
    destination_process: ProcessPtr,
    /// 受け手の引数が省略可能 (`U?`) か (docs/spec/conditional-dataflow.md §4.2)。
    /// 最初に値なしを送るときに受け手の profile から決めて覚える。接続を作るときは送り手を
    /// 書き込みロックしているので、自分自身への接続で受け手をロックできないため
    receiver_optional: OnceLock<bool>,
    /// span の名前と属性 (docs/spec/telemetry.md §6.3)。feature otel が無ければ大きさ 0
    span_info: ConnectionSpanInfo,
}

impl DestinationConnectionImpl {
    pub fn new_from_manifest(
        connection_manifest: ConnectionManifest,
        destination_process: ProcessPtr,
    ) -> Self {
        let profile: ConnectionProfile = connection_manifest.into();
        DestinationConnectionImpl {
            span_info: ConnectionSpanInfo::new(&profile),
            profile,
            destination_process,
            receiver_optional: OnceLock::new(),
        }
    }

    /// 受け手の引数が省略可能か。profile を取れなければ省略可能でないとみなし、覚えない
    fn receiver_optional(&self) -> bool {
        if let Some(v) = self.receiver_optional.get() {
            return *v;
        }
        let arg_name = self.profile.arg_name.as_str();
        match self.destination_process.lock().and_then(|p| p.profile()) {
            Ok(profile) => {
                let v = crate::types::is_optional_schema(crate::types::argument_schema(
                    &profile, arg_name,
                ));
                *self.receiver_optional.get_or_init(|| v)
            }
            Err(e) => {
                log::warn!(
                    "DestinationConnection({}): 受け手の profile を取れませんでした ({e})",
                    self.identifier()
                );
                false
            }
        }
    }
}

impl Connection for DestinationConnectionImpl {
    fn identifier(&self) -> ConnectionIdentifier {
        self.profile.clone().into() //identifier.clone()
    }

    fn connection_type(&self) -> ConnectionType {
        self.profile.connection_type.clone()
    }

    fn profile(&self) -> ConnectionProfile {
        self.profile.clone()
    }
}

impl DestinationConnection for DestinationConnectionImpl {
    fn execute_destination(&self) -> JuizResult<CapsulePtr> {
        log::trace!("DestinationConnectionImpl::execute_destination() called");
        self.destination_process.lock()?.execute()
    }

    fn push(&self, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        log::trace!("DestinationConnectionImpl::push() called");
        // 下流の push_by はこの span の子になる (docs/spec/telemetry.md §6.3)
        let span = telemetry::connection_span(&self.span_info, ConnectionOperation::Push);
        // case があれば、枝が合うときだけ中身を流し、合わなければ値なしとして扱う (§10.2)
        let value = match self.profile.case.as_deref() {
            Some(case) if self.connection_type() != ConnectionType::Pull => {
                let was_none = value.is_none_marked();
                let v = super::case::select_case(case, value, &self.identifier().to_string());
                if v.is_none_marked() && !was_none {
                    span.case_unmatched();
                }
                v
            }
            _ => value,
        };
        // 値なし (docs/spec/conditional-dataflow.md §4.2) は送らない。受け手の引数が省略可能なら、
        // 印のない null を送る (§4.6)
        let value = if value.is_none_marked() {
            if self.connection_type() == ConnectionType::Pull || !self.receiver_optional() {
                log::trace!("DestinationConnectionImpl::push(): 値なしなので送りません");
                return Ok(value);
            }
            CapsulePtr::from(Value::Null)
        } else {
            value
        };
        let r = match self.connection_type() {
            ConnectionType::Push => self
                .destination_process
                .lock()?
                .push_by(self.profile.arg_name.as_str(), value),
            // 下流は実行せず、inlet に入れて updated を立てるだけ。輪でも止まらないよう読み出しロックで
            // (docs/spec/conditional-dataflow.md §3.2)
            ConnectionType::Apply => self
                .destination_process
                .lock()?
                .apply_by(self.profile.arg_name.as_str(), value),
            _ => Ok(value),
        };
        span.record(&r);
        r
    }
}
