//! System の conf の型 (リファクタリング Step 11、issue #754)
//!
//! conf (`juiz.conf` の YAML、`System::new` に渡す JSON) の一番上の項目を構造体にしたもの。
//! キーの名前と形は 0.11 と同じで、ここで変えたものはない ([`System::from_config`] は
//! [`SystemConfig::to_value`] の JSON を [`System::new`] に渡すのと同じ)。
//!
//! - 一番上の配列の項目は、空なら JSON に書かない (書かないのと意味は同じ)。
//! - 項目の中身は、すでに型があるもの (EC の manifest) は型で、それ以外はこれまでどおり JSON のまま持つ。
//!   Process・Container などの各要素は、読み込むところ (system_builder) で manifest の型にし、
//!   Process の知らないキーの警告もそこで出す (これまでと同じ)。
//! - ここに無い一番上の項目は [`SystemConfig::others`] にそのまま残す。一番上の知らないキーは、
//!   これまでどおり警告もエラーも出さない (プラグインや外のブローカーが自分の項目を置くため)。
//! - 配列のはずの項目が配列でないなど、形の違う conf は [`SystemConfig::try_from`] がエラーにする。
//!   [`System::new`] はこれまでどおり JSON のまま読むので、そうした conf の扱いは 0.11 と変わらない。

use serde::{Deserialize, Serialize};

use crate::ecs::ExecutionContextManifest;
use crate::prelude::*;

/// conf の `ecs` の各要素。EC の manifest と、bind する Process の一覧
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ExecutionContextConfig {
    #[serde(flatten)]
    pub manifest: ExecutionContextManifest,
    /// bind する Process。各要素は Process の識別子の文字列か `{type_name, name, ...}`。
    /// conf に `bind: []` と書いたものも読み戻せるように、無いときと空のときを分ける
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<Vec<Value>>,
}

impl ExecutionContextConfig {
    pub fn new(manifest: ExecutionContextManifest) -> Self {
        Self {
            manifest,
            bind: None,
        }
    }

    /// bind する Process を足す
    pub fn bind(mut self, process: impl Into<Value>) -> Self {
        self.bind.get_or_insert_with(Vec::new).push(process.into());
        self
    }
}

impl TryFrom<&Value> for ExecutionContextConfig {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(value: &Value) -> Result<Self, Self::Error> {
        // type_name が無いときのエラーは manifest と同じにする
        let _ = ExecutionContextManifest::try_from(value.clone())?;
        Ok(serde_json::from_value(value.clone())?)
    }
}

/// System の conf。キーの意味は公式サイトの「設定ファイル」と docs/spec の各仕様を見る
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SystemConfig {
    /// System の名前
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// System の既定のネームスペース (docs/spec の namespace)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// .juizapp の情報 (docs/spec/app-package.md)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<Value>,
    /// 読み込むプラグイン (`process_factories`・`container_factories`・`ec_factories`・`broker_factories` など)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub containers: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub composites: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub composite_containers: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ecs: Vec<ExecutionContextConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub topics: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub brokers: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broker_proxies: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subsystems: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mastersystem: Option<Value>,
    /// Transformations (docs/spec/transformations.md §11)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transforms: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pose_listeners: Vec<Value>,
    /// `http_broker`・`naming`・`telemetry`・`type_check`・`max_frame_bytes` など
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<Value>,
    /// ここに無い一番上の項目
    #[serde(flatten)]
    pub others: serde_json::Map<String, Value>,
}

impl SystemConfig {
    /// 名前だけの conf
    pub fn new(name: &str) -> Self {
        Self {
            name: Some(name.to_owned()),
            ..Default::default()
        }
    }

    /// JSON にする。[`System::new`] に渡すものと同じ形
    pub fn to_value(&self) -> JuizResult<Value> {
        Ok(serde_json::to_value(self)?)
    }

    /// `option.<key>` (無ければ None)
    pub fn option(&self, key: &str) -> Option<&Value> {
        self.option.as_ref().and_then(|o| o.get(key))
    }

    /// `option.<key>` を `value` にする
    pub fn set_option(&mut self, key: &str, value: Value) -> JuizResult<()> {
        let option = self.option.get_or_insert_with(|| jvalue!({}));
        get_hashmap_mut(option)?.insert(key.to_owned(), value);
        Ok(())
    }

    /// 一番上の項目 `key` を `value` にする。型のある項目は形を確かめる
    pub fn set(&mut self, key: &str, value: Value) -> JuizResult<()> {
        let mut v = self.to_value()?;
        get_hashmap_mut(&mut v)?.insert(key.to_owned(), value);
        *self = SystemConfig::try_from(v)?;
        Ok(())
    }
}

impl TryFrom<Value> for SystemConfig {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(value: Value) -> Result<Self, Self::Error> {
        SystemConfig::try_from(&value)
    }
}

impl TryFrom<&Value> for SystemConfig {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(value: &Value) -> Result<Self, Self::Error> {
        if !value.is_object() {
            return Err(juiz_sdk::anyhow::anyhow!(JuizError::ValueIsNotObjectError {
                value: value.clone()
            }));
        }
        // EC は type_name が無いときのエラーを manifest と同じにする
        if let Some(ecs) = value.get("ecs").and_then(|v| v.as_array()) {
            for ec in ecs {
                ExecutionContextConfig::try_from(ec)?;
            }
        }
        Ok(serde_json::from_value(value.clone())?)
    }
}

impl TryFrom<&SystemConfig> for Value {
    type Error = juiz_sdk::anyhow::Error;
    fn try_from(c: &SystemConfig) -> Result<Self, Self::Error> {
        c.to_value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_conf_with_unknown_keys() {
        let v = jvalue!({
            "name": "sys",
            "plugins": {"process_factories": {"increment_process": {"path": "./target"}}},
            "processes": [{"type_name": "increment_process", "name": "inc0", "p_apply": {"arg1": 1}}],
            "ecs": [{"type_name": "TimerEC", "name": "timer0", "rate": 10.0,
                     "bind": [{"type_name": "increment_process", "name": "inc0"}]}],
            "option": {"http_broker": {"start": false}},
            "my_plugin_section": {"anything": 1}
        });
        let c = SystemConfig::try_from(&v).unwrap();
        assert_eq!(c.name.as_deref(), Some("sys"));
        assert_eq!(c.ecs[0].manifest.type_name, "TimerEC");
        assert_eq!(c.ecs[0].manifest.extra["rate"], jvalue!(10.0));
        assert_eq!(c.ecs[0].bind.as_ref().map(Vec::len), Some(1));
        assert_eq!(c.option("http_broker"), Some(&jvalue!({"start": false})));
        assert_eq!(c.others["my_plugin_section"], jvalue!({"anything": 1}));
        assert_eq!(c.to_value().unwrap(), v);
    }

    #[test]
    fn builds_a_conf() {
        let mut c = SystemConfig::new("sys");
        c.ecs.push(
            ExecutionContextConfig::new(ExecutionContextManifest::new("TimerEC").name("t0").with("rate", 1.0))
                .bind("core://core/process/inc0::increment_process"),
        );
        c.set_option("http_broker", jvalue!({"start": false})).unwrap();
        c.set("processes", jvalue!([{"type_name": "p", "name": "p0"}])).unwrap();
        assert_eq!(
            c.to_value().unwrap(),
            jvalue!({
                "name": "sys",
                "processes": [{"type_name": "p", "name": "p0"}],
                "ecs": [{"type_name": "TimerEC", "name": "t0", "rate": 1.0,
                         "bind": ["core://core/process/inc0::increment_process"]}],
                "option": {"http_broker": {"start": false}}
            })
        );
    }

    #[test]
    fn wrong_shapes_are_errors() {
        assert!(SystemConfig::try_from(jvalue!(1)).is_err());
        assert!(SystemConfig::try_from(jvalue!({"processes": {"a": 1}})).is_err());
        assert!(SystemConfig::try_from(jvalue!({"ecs": [{"name": "x"}]})).is_err());
        assert!(SystemConfig::new("s").set("ecs", jvalue!([{"name": "x"}])).is_err());
    }
}
