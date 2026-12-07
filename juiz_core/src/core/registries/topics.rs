//! Topic の登録所 (issue #749)。Topic と、conf の topics: の設定と、C ABI のブローカーの Topic の口を持つ

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::Arc;

use juiz_sdk::connections::ConnectionManifest;
use juiz_sdk::topic_identifier::TopicIdentifier;
use uuid::Uuid;

use crate::connections::connection_builder::connection_builder;
use crate::prelude::*;
use crate::topics::{SharedMemoryConfig, TopicPort, TopicPtr};

pub struct TopicRegistry {
    system_uuid: Uuid,
    /// 完全な名前 (ネームスペース付き) → Topic
    topics: HashMap<String, TopicPtr>,
    /// conf の topics: の共有メモリの設定 (解決した Topic の名前 → 設定)。Topic を作るときに当てる
    settings: HashMap<String, SharedMemoryConfig>,
    /// C ABI のブローカーの Topic の口 (docs/spec/broker-plugin-abi.md §16.4)
    ports: Vec<Arc<dyn TopicPort>>,
}

/// 名前で引く・一覧を回すなど、読むだけの操作はそのまま使う
impl Deref for TopicRegistry {
    type Target = HashMap<String, TopicPtr>;
    fn deref(&self) -> &Self::Target {
        &self.topics
    }
}

impl TopicRegistry {
    pub fn new(system_uuid: Uuid) -> Self {
        TopicRegistry {
            system_uuid,
            topics: HashMap::new(),
            settings: HashMap::new(),
            ports: Vec::new(),
        }
    }

    /// その名前の Topic。無ければ作る (conf の topics: の設定があれば当てる)
    pub fn get_or_create(&mut self, name: &str) -> JuizResult<TopicPtr> {
        if let Some(t) = self.topics.get(name) {
            return Ok(t.clone());
        }
        log::trace!("do_create_topic({name}) called");
        let topic = TopicPtr::new(name, self.system_uuid);
        topic.set_shared_memory(self.settings.get(name).cloned())?;
        self.topics.insert(name.to_owned(), topic.clone());
        Ok(topic)
    }

    /// conf の topics: の設定を覚え、もうある Topic にも当てる (docs/spec/large-data.md §6.1)
    pub fn set_settings(
        &mut self,
        settings: HashMap<String, SharedMemoryConfig>,
    ) -> JuizResult<()> {
        for (name, topic) in self.topics.iter() {
            if let Some(c) = settings.get(name) {
                topic.set_shared_memory(Some(c.clone()))?;
            }
        }
        self.settings = settings;
        Ok(())
    }

    /// C ABI のブローカーの Topic の口を足す
    pub fn add_port(&mut self, port: Arc<dyn TopicPort>) {
        self.ports.push(port);
    }

    /// 動いている (止まっていない) Topic の口
    pub fn open_ports(&self) -> impl Iterator<Item = &Arc<dyn TopicPort>> {
        self.ports.iter().filter(|p| !p.is_closed())
    }

    /// `process` の出力を Topic `name` (解決済みの完全な名前、issue #149) に出す
    pub fn publish(&mut self, process: ProcessPtr, name: &str) -> JuizResult<()> {
        let topic = self.get_or_create(name)?;
        // Topic の既存の subscribe 側と型を比べる (issue #193)
        let schema = process.lock()?.profile()?.into_manifest().output_schema;
        topic.check_publisher(schema.as_ref())?;
        let process_id = process.identifier().to_string();
        let manifest = ConnectionManifest::new(
            ConnectionType::Push,
            process.identifier(),
            "input".to_owned(),
            topic.process_ptr().identifier(),
        );
        connection_builder::connect(process, topic.process_ptr(), &manifest)?;
        topic.set_publisher_type(&process_id, schema.clone())?;
        // C ABI のブローカーの Topic の口に知らせる (docs/spec/broker-plugin-abi.md §16.4 の出すの 1)
        crate::topics::external::notify_publish(&mut self.ports, &topic, schema.as_ref());
        Ok(())
    }

    /// Topic `name` (解決済みの完全な名前) の値を `process` の引数 `arg_name` に渡す
    pub fn subscribe(&mut self, process: ProcessPtr, arg_name: &str, name: &str) -> JuizResult<()> {
        let topic = self.get_or_create(name)?;
        // Topic の既存の publish 側と型を比べる (issue #193)
        let profile = process.lock()?.profile()?;
        let schema = crate::types::argument_schema(&profile, arg_name).cloned();
        topic.check_subscriber(schema.as_ref())?;
        let process_id = process.identifier().to_string();
        let manifest = ConnectionManifest::new(
            ConnectionType::Push,
            topic.process_ptr().identifier(),
            arg_name.to_owned(),
            process.identifier(),
        );
        connection_builder::connect(topic.process_ptr(), process, &manifest)?;
        topic.set_subscriber_type(&process_id, arg_name, schema)?;
        Ok(())
    }

    pub fn ids(&self) -> JuizResult<Vec<TopicIdentifier>> {
        self.topics
            .values()
            .map(|topic| topic.name().to_owned().try_into())
            .collect()
    }

    pub fn profiles_full(&self) -> JuizResult<Vec<Value>> {
        self.topics.values().map(|t| t.profile()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::registries::testing::*;
    use crate::core::registries::ProcessRegistry;

    #[test]
    fn get_or_create_returns_same_topic() {
        let mut r = TopicRegistry::new(Uuid::new_v4());
        let a = r.get_or_create("robot/out").unwrap();
        let b = r.get_or_create("robot/out").unwrap();
        assert_eq!(a.process_ptr().identifier(), b.process_ptr().identifier());
        assert_eq!(r.len(), 1);
        assert!(r.contains_key("robot/out"));
        assert_eq!(r.ids().unwrap().len(), 1);
        assert_eq!(r.profiles_full().unwrap().len(), 1);
    }

    #[test]
    fn settings_are_applied_to_existing_and_new_topics() {
        let mut r = TopicRegistry::new(Uuid::new_v4());
        r.get_or_create("a").unwrap();
        let config = SharedMemoryConfig::default();
        let settings = HashMap::from([("a".to_owned(), config.clone()), ("b".to_owned(), config)]);
        r.set_settings(settings).unwrap();
        r.get_or_create("b").unwrap();
        for name in ["a", "b"] {
            assert!(r.get(name).unwrap().profile().is_ok());
        }
    }

    #[test]
    fn publish_and_subscribe_relay_value() {
        let mut processes = ProcessRegistry::new();
        processes
            .register_factory("inc", increment_factory("inc"))
            .unwrap();
        let src = processes
            .create(&ProcessManifest::new("inc").name("src"))
            .unwrap();
        let dst = processes
            .create(&ProcessManifest::new("inc").name("dst"))
            .unwrap();
        let mut r = TopicRegistry::new(Uuid::new_v4());
        r.publish(src.clone(), "t").unwrap();
        r.subscribe(dst.clone(), "arg1", "t").unwrap();
        let topic = r.get("t").unwrap();
        assert_eq!(topic.num_local_publishers().unwrap(), 1);
        assert_eq!(topic.num_local_subscribers().unwrap(), 1);
        // src を動かすと Topic を通って dst に届く
        src.lock_mut()
            .unwrap()
            .p_apply("arg1", jvalue!(1).into())
            .ok();
        src.lock().unwrap().execute().unwrap();
        let out = dst.lock().unwrap().get_output();
        assert_eq!(out.lock_as_value(|v| v.clone()).unwrap(), jvalue!(3));
    }
}
