//! ExecutionContext の manifest・profile・状態の型 (リファクタリング Step 11、issue #754)
//!
//! これまで `ec_create(&Value)`・`ec_profile() -> Value` のように JSON のまま渡していたものを型にした。
//! ワイヤの JSON (`execution_context/*` の要求と応答) は変えない。
//! EC の種類ごとの項目 (TimerEC の `rate` など) は決まっていないので、どちらの型も
//! 知らない項目を `extra` にそのまま持つ (`#[serde(flatten)]`)。

use std::fmt::Display;

use juiz_sdk::identifier::ProcessIdentifier;
use serde::{Deserialize, Serialize};

use crate::prelude::*;

/// ExecutionContext の状態。JSON では `"STARTED"`・`"STOPPED"`・`"UNKNOWN"` の文字列
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionContextState {
    STARTED = 1,
    STOPPED = 2,
    UNKNOWN = 99,
}

impl ExecutionContextState {
    pub fn to_i64(&self) -> i64 {
        *self as i64
    }

    /// 数から状態にする。知らない数は UNKNOWN
    pub fn from(i: i64) -> Self {
        match i {
            1 => ExecutionContextState::STARTED,
            2 => ExecutionContextState::STOPPED,
            _ => ExecutionContextState::UNKNOWN,
        }
    }
}

impl Display for ExecutionContextState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ExecutionContextState::STARTED => "STARTED",
            ExecutionContextState::STOPPED => "STOPPED",
            ExecutionContextState::UNKNOWN => "UNKNOWN",
        })
    }
}

/// ExecutionContext を作るときの manifest (conf の `ecs` の各要素、`execution_context/create` の `__manifest__`)。
///
/// `name` が無ければ作るときに `<type_name>0` にする。EC の種類ごとの項目 (TimerEC の `rate` など) は `extra` に入る
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ExecutionContextManifest {
    pub type_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// EC の種類ごとの項目と、ほかの知らない項目
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

impl ExecutionContextManifest {
    pub fn new(type_name: &str) -> Self {
        Self {
            type_name: type_name.to_owned(),
            ..Default::default()
        }
    }

    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.to_owned());
        self
    }

    /// EC の種類ごとの項目を足す (TimerEC の `rate` など)
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.extra.insert(key.to_owned(), value.into());
        self
    }
}

impl TryFrom<Value> for ExecutionContextManifest {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(value: Value) -> Result<Self, Self::Error> {
        if !value.is_object() {
            return Err(juiz_sdk::anyhow::anyhow!(JuizError::ValueIsNotObjectError { value }));
        }
        let _ = obj_get_str(&value, "type_name")?;
        Ok(serde_json::from_value(value)?)
    }
}

impl TryFrom<&ExecutionContextManifest> for Value {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(m: &ExecutionContextManifest) -> Result<Self, Self::Error> {
        Ok(serde_json::to_value(m)?)
    }
}

/// ExecutionContext の profile (`execution_context/profile`・`create`・`destroy` の応答)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionContextProfile {
    pub identifier: Identifier,
    pub type_name: String,
    pub name: String,
    pub class_name: String,
    pub broker_type_name: String,
    pub broker_name: String,
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub auto_start: bool,
    pub state: ExecutionContextState,
    /// bind した Process
    #[serde(default)]
    pub targets: Vec<ProcessIdentifier>,
    /// EC の種類ごとの項目 (TimerEC の `rate` など)
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

impl TryFrom<Value> for ExecutionContextProfile {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(value: Value) -> Result<Self, Self::Error> {
        Ok(serde_json::from_value(value)?)
    }
}

impl TryFrom<&ExecutionContextProfile> for Value {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(p: &ExecutionContextProfile) -> Result<Self, Self::Error> {
        Ok(serde_json::to_value(p)?)
    }
}

impl TryFrom<ExecutionContextProfile> for Value {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(p: ExecutionContextProfile) -> Result<Self, Self::Error> {
        Value::try_from(&p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_is_a_string_in_json() {
        assert_eq!(
            serde_json::to_value(ExecutionContextState::STARTED).unwrap(),
            jvalue!("STARTED")
        );
        let s: ExecutionContextState = serde_json::from_value(jvalue!("STOPPED")).unwrap();
        assert_eq!(s, ExecutionContextState::STOPPED);
        assert_eq!(ExecutionContextState::from(99).to_string(), "UNKNOWN");
        assert_eq!(ExecutionContextState::STOPPED.to_i64(), 2);
    }

    #[test]
    fn manifest_keeps_type_specific_keys() {
        let v = jvalue!({"type_name": "TimerEC", "name": "timer0", "rate": 10.0});
        let m = ExecutionContextManifest::try_from(v.clone()).unwrap();
        assert_eq!(m.name.as_deref(), Some("timer0"));
        assert_eq!(m.extra["rate"], jvalue!(10.0));
        assert_eq!(Value::try_from(&m).unwrap(), v);
        assert_eq!(
            Value::try_from(&ExecutionContextManifest::new("TimerEC").name("timer0").with("rate", 10.0))
                .unwrap(),
            v
        );
    }

    #[test]
    fn manifest_needs_type_name() {
        assert!(ExecutionContextManifest::try_from(jvalue!({"name": "x"})).is_err());
        assert!(ExecutionContextManifest::try_from(jvalue!(1)).is_err());
    }

    #[test]
    fn profile_round_trips() {
        let v = jvalue!({
            "auto_start": false, "broker_name": "core", "broker_type_name": "core",
            "class_name": "execution_context",
            "identifier": "core://core/execution_context/timer0::TimerEC",
            "name": "timer0", "namespace": "", "rate": 100.0, "state": "STOPPED",
            "targets": [], "type_name": "TimerEC"
        });
        let p = ExecutionContextProfile::try_from(v.clone()).unwrap();
        assert_eq!(p.state, ExecutionContextState::STOPPED);
        assert_eq!(p.extra["rate"], jvalue!(100.0));
        assert_eq!(Value::try_from(&p).unwrap(), v);
    }
}
