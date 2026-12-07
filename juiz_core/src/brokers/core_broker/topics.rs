//! Topic の API (issue #749 で core_broker.rs から分けた)

use super::*;

impl TopicBrokerProxy for CoreBroker {
    fn topic_list(&self) -> JuizResult<Vec<TopicIdentifier>> {
        let mut ids = self.worker().store().topics_list_ids()?;
        if true {
            for ssp in self.subsystem_proxies.iter() {
                let proxy = ssp.broker_proxy();

                let mut plist = juiz_borrow(&proxy)?.topic_list()?;
                ids.append(&mut plist);
            }
        }
        Ok(ids.into())
    }

    fn topic_push(
        &self,
        name: &str,
        capsule: CapsulePtr,
        pushed_system_uuid: Option<Uuid>,
    ) -> JuizResult<()> {
        log::trace!("topic_push(name={name}) called");
        match self.worker().store().topics.get(name) {
            Some(topic) => {
                let r = topic.push(capsule, pushed_system_uuid);
                log::trace!("topic_push(name={name}) exit");
                r
            }
            None => Err(anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: name.to_owned() + ":topic"
            })),
        }
    }

    fn topic_request_subscribe_via(
        &mut self,
        name: &str,
        opt_system_uuid: Option<Uuid>,
        via: &[Uuid],
    ) -> JuizResult<Value> {
        log::trace!(
            "topic_request_subscribe(name={name}, uuid={opt_system_uuid:?}, via={via:?}) called"
        );
        let mut do_subscribe = false;
        for (topic_name, topic) in self.worker().store().topics.iter() {
            if topic_name.as_str() == name {
                if topic.num_local_subscribers()? > 0 {
                    log::trace!("found subscriber of topic(name={name})");
                    do_subscribe = true;
                }
            }
        }
        let my_uuid = parse_uuid_value(&self.system_uuid()?)?;
        // ここでシステムとマスターシステムに問い合わせて、subscribe要求があれば、自身にTopicを追加して、
        // Systemに対するProxyを新しく生成したTopicに登録してデータがリレーされるようにする
        for (ssp, next_via) in self.topic_request_targets(my_uuid, opt_system_uuid, via) {
            let result = juiz_write(&ssp.broker_proxy())
                .and_then(|mut bp| bp.topic_request_subscribe_via(name, Some(my_uuid), &next_via));
            if !Self::topic_request_answer(result, "subscribe", name, &ssp) {
                continue;
            }
            // システムが購読を希望していたら、自分のlocalにTopicPtrを作り、それと相手システムを接続する
            log::trace!(
                "found subscriber of topic(name={name}) in System({})",
                ssp.uuid()
            );
            let topic = self.worker_mut().create_topic(name.to_owned())?;
            topic.register_subscriber_subsystem(ssp.clone())?;
            do_subscribe = true;
        }
        Ok(jvalue!({"subscribe": do_subscribe}))
    }

    fn topic_request_publish_via(
        &mut self,
        name: &str,
        opt_system_uuid: Option<Uuid>,
        via: &[Uuid],
    ) -> JuizResult<Value> {
        log::trace!(
            "topic_request_publish(name={name}, uuid={opt_system_uuid:?}, via={via:?}) called"
        );

        let opt_parent_system = opt_system_uuid.and_then(|uuid| self.find_subsystem_by_uuid(uuid));

        //まず、自分がpublisherならばtrueを返す準備。
        let mut do_publish = false;
        for (topic_name, topic) in self.worker().store().topics.iter() {
            if topic_name.as_str() == name {
                if topic.num_local_publishers()? > 0 {
                    // 該当する名前をもつTopicをPublishするものを持っている。
                    do_publish = true;
                    if let Some(parent_system) = opt_parent_system.as_ref() {
                        topic.register_subscriber_subsystem(parent_system.clone())?;
                    }
                }
            }
        }

        // マスターシステムとサブシステムに問い合わせる。publisher として true を返してきたら、
        // 自分の local に TopicPtr を作り、呼び出し元のシステムへデータがリレーされるようにする
        let my_uuid = parse_uuid_value(&self.system_uuid()?)?;
        for (ssp, next_via) in self.topic_request_targets(my_uuid, opt_system_uuid, via) {
            let result = juiz_write(&ssp.broker_proxy())
                .and_then(|mut bp| bp.topic_request_publish_via(name, Some(my_uuid), &next_via));
            if !Self::topic_request_answer(result, "publish", name, &ssp) {
                continue;
            }
            log::trace!("System({}) publishes topic({})", ssp.uuid(), name);
            let topic = self.worker_mut().create_topic(name.to_owned())?;
            if let Some(parent_system) = opt_parent_system.as_ref() {
                topic.register_subscriber_subsystem(parent_system.clone())?;
            }
            do_publish = true;
        }
        Ok(jvalue!({"publish": do_publish}))
    }
}

impl CoreBroker {
    /// topic/request_subscribe・request_publish を転送する相手 (マスターシステムとサブシステム) と、
    /// 相手に渡す `via` の組。
    ///
    /// 呼び出し元 (`opt_system_uuid`) と、この問い合わせが通ってきた System (`via`) には転送しない。
    /// 通ってきた System は応答を待っていて、そこへ戻すと輪になって止まる (issue #449)。
    /// 呼び出し元が無い (`None`) ときは、これまでどおり転送しない。
    pub(super) fn topic_request_targets(
        &self,
        my_uuid: Uuid,
        opt_system_uuid: Option<Uuid>,
        via: &[Uuid],
    ) -> Vec<(SubSystemProxy, Vec<Uuid>)> {
        let Some(caller) = opt_system_uuid else {
            return Vec::new();
        };
        if via.contains(&my_uuid) {
            // 自分を通ってきた問い合わせが戻ってきた。転送すると自分の応答待ちに当たる
            log::debug!("topic request came back to this System(uuid={my_uuid}) through {via:?}. Not forwarded.");
            return Vec::new();
        }
        let mut next_via: Vec<Uuid> = via.to_vec();
        for u in [caller, my_uuid] {
            if !next_via.contains(&u) {
                next_via.push(u);
            }
        }
        let mut targets: Vec<(SubSystemProxy, Vec<Uuid>)> = Vec::new();
        for ssp in self.connected_systems() {
            if next_via.contains(ssp.uuid()) {
                continue;
            }
            if targets.iter().any(|(t, _)| t.uuid() == ssp.uuid()) {
                continue;
            }
            targets.push((ssp.clone(), next_via.clone()));
        }
        targets
    }

    /// 転送した問い合わせの答え。失敗しても (相手が止まっている・応答待ちで時間切れなど) 自分の問い合わせは
    /// 続ける (issue #449)。失敗は false として扱い、警告だけ出す
    pub(super) fn topic_request_answer(
        result: JuizResult<Value>,
        key: &str,
        name: &str,
        ssp: &SubSystemProxy,
    ) -> bool {
        match result.and_then(|v| obj_get_bool(&v, key)) {
            Ok(b) => b,
            Err(e) => {
                log::warn!(
                    "topic/request_{key}(name={name}) to System(uuid={}) failed. The topic is not relayed through it. {e:#}",
                    ssp.uuid()
                );
                false
            }
        }
    }
}
