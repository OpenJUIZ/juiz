//! サブシステム・マスターシステムの追加と取り外し (issue #749 で core_broker.rs から分けた)
//!
//! 相手への問い合わせは、自分のロックを外して行う (issue #159)。準備と仕上げだけロックを持つ。

use super::*;

impl CoreBrokerPtr {
    /// サブシステムの追加。相手への問い合わせはロックを外して行う (issue #159)。
    pub fn system_add_subsystem(&self, profile: Value) -> JuizResult<Value> {
        log::trace!("【呼出】CoreBrokerPtr::system_add_subsystem({profile})");
        let plan = self.lock()?.prepare_add_subsystem(profile)?;
        let uuid = plan.query_uuid()?;
        self.lock()?.check_subsystem_not_registered(&uuid)?;
        plan.negotiate()?;
        self.lock_mut()?.finish_add_subsystem(&plan, uuid)?;
        Ok(plan.profile)
    }

    /// マスターシステムの追加。相手への問い合わせはロックを外して行う (issue #159)。
    pub fn system_add_mastersystem(&self, profile: Value) -> JuizResult<Value> {
        log::trace!("【呼出】CoreBrokerPtr::system_add_mastersystem({profile})");
        let plan = self.lock()?.prepare_add_mastersystem(profile)?;
        let uuid = plan.negotiate()?;
        self.lock_mut()?.finish_add_mastersystem(&plan, uuid)?;
        Ok(plan.profile)
    }

    /// つないでいるマスターシステムとサブシステムを忘れる。
    /// 終了処理が走らずに止まったとき (強制終了など) を再現するテスト用 (issue #303)
    #[doc(hidden)]
    pub fn forget_connected_systems(&self) -> JuizResult<()> {
        let mut cb = self.lock_mut()?;
        cb.master_system_proxies.clear();
        cb.subsystem_proxies.clear();
        Ok(())
    }

    /// つないでいるマスターシステムとサブシステムに、自分の登録を外してもらう (issue #303)。
    /// System の終了処理から呼ぶ。
    ///
    /// 相手が先に止まっているなどで届かなくても終了処理を続けられるように、エラーは返さずログだけ出す。
    pub fn leave_connected_systems(&self) -> JuizResult<()> {
        let (peers, my_uuid) = {
            let mut cb = self.lock_mut()?;
            let mut peers: Vec<SubSystemProxy> = Vec::new();
            let masters: Vec<SubSystemProxy> = cb.master_system_proxies.drain(..).collect();
            for ssp in masters.into_iter().chain(cb.subsystem_proxies.drain(..)) {
                if !peers.iter().any(|p| p.uuid() == ssp.uuid()) {
                    peers.push(ssp);
                }
            }
            (peers, cb.system_store.uuid()?)
        };
        // 相手への問い合わせはロックを外して行う (issue #159 と同じ理由)
        for peer in peers {
            log::debug!(
                "System({})に、このシステム({my_uuid})の登録を外すよう伝えます。",
                peer.uuid()
            );
            let result = juiz_write(&peer.broker_proxy())
                .and_then(|mut bp| bp.system_remove_subsystem(my_uuid));
            match result {
                Ok(_) => log::info!(
                    "System({})からこのシステム({my_uuid})の登録を外しました。",
                    peer.uuid()
                ),
                Err(e) => log::warn!(
                    "System({})からこのシステム({my_uuid})の登録を外せませんでした。{e}",
                    peer.uuid()
                ),
            }
        }
        Ok(())
    }
}

/// サブシステムの追加のうち、自分のロックを持って準備した分 (issue #159)。
///
/// 相手への問い合わせ ([`AddSubsystemPlan::query_uuid`], [`AddSubsystemPlan::negotiate`]) はロックを外して行う。
/// ロックを持ったまま問い合わせると、その間に相手から来た list などの再帰的な問い合わせが自分のロック待ちになり、
/// 互いの応答を待って止まる。
pub(crate) struct AddSubsystemPlan {
    profile: Value,
    /// mastersystem 情報付きのリクエスト (相手が add_mastersystem の中から送ってきた確認) か
    confirmation_request: bool,
    uuid_value: Option<Value>,
    bp: Arc<RwLock<dyn BrokerProxy>>,
    my_uuid: Uuid,
    /// 自分が持っているブローカーの (type_name, name)
    my_brokers: Vec<(String, String)>,
}

/// 相手から受け取った UUID の値 (文字列) を読む。文字列でない・UUID の形でないときはエラー (issue #745)
pub(super) fn parse_uuid_value(uuid_value: &Value) -> JuizResult<Uuid> {
    let uuid_str = uuid_value.as_str().ok_or_else(|| {
        anyhow!(JuizError::InvalidArgumentError {
            message: format!("uuid ({uuid_value}) is not a string")
        })
    })?;
    Uuid::parse_str(uuid_str).map_err(|e| {
        anyhow!(JuizError::InvalidArgumentError {
            message: format!("uuid ({uuid_str}) is invalid: {e}")
        })
    })
}

impl AddSubsystemPlan {
    /// 相手の UUID を得る。profile に含まれていなければ相手に問い合わせる。
    pub(super) fn query_uuid(&self) -> JuizResult<Uuid> {
        let uuid_value = match &self.uuid_value {
            Some(v) => v.clone(),
            None => {
                log::debug!("【system_add_subsystem】関数に渡されたprofileにuuidが含まれていません。サブシステムから直接UUIDを取得します。");
                juiz_borrow(&self.bp)?.system_uuid()?
            }
        };
        let uuid = parse_uuid_value(&uuid_value)?;
        let uuid_str = uuid.to_string();
        log::debug!("【system_add_subsystem】UUID ({uuid_str}) 取得に成功しました。");
        Ok(uuid)
    }

    /// 相手のプロファイルを確かめ、確認のリクエストでなければ相手にマスター側の情報を送る。
    pub(super) fn negotiate(&self) -> JuizResult<()> {
        let profile = &self.profile;
        let ssprofile = juiz_borrow(&self.bp)?
            .profile_full()
            .context("subsystem_proxy.broker_proxy().profile_full() in system_add_subsystem")?;
        log::info!("Added subsystem({})", ssprofile);

        // 相手にこちら側のBrokerの名前を教えるために検索
        // 自分が保持しているbrokerの中に、サブシステム追加時にリクエストがあった
        // type_nameと同じtype_nameを持っているものがいるかどうかを検索する
        // つまり、リクエストされたプロトコルに対応しているかどうかを確認している。
        let broker_type = get_str(&ssprofile, "type_name")?;
        let mut broker_name: Option<String> = None;
        for (broker_broker_type, name) in self.my_brokers.iter() {
            log::debug!("system includes broker ({broker_broker_type})");
            if broker_broker_type == broker_type {
                broker_name = Some(name.clone());
            }
        }
        let Some(broker_name) = broker_name else {
            log::error!("Broker (type={broker_type}) can not be found.");
            return Err(anyhow!(JuizError::InvalidArgumentError {
                message: "system_add_subsystem() failed. Invalid argument".to_owned()
            }));
        };
        log::debug!("In system_add_subsystem({profile}), now connecting to subsystem({ssprofile}) with broker(type_name={broker_type})");
        // 確認のためのリクエストでなければ
        if !self.confirmation_request {
            log::debug!("In system_add_subsystem({profile}), this is NOT confirmation request.");
            // 相手にmaster側のproxyのbrokerのタイプや名前を教える
            let master_profile = jvalue!({
                "subsystem": {
                    "uuid": self.my_uuid.to_string(),
                    "broker_type": broker_type,
                    "broker_name": broker_name,
                }
            });
            log::info!("In system_add_subsystem({profile}), sending back master_profile: {master_profile:}");
            juiz_write(&self.bp)?
                .system_add_mastersystem(master_profile)
                .or_else(|e| {
                    log::error!("subsystem_proxy.broker_proxy().system_add_mastersystem() failed. Error: {e:?}");
                    Err(e)
                })?;
        }
        Ok(())
    }
}

/// マスターシステムの追加のうち、自分のロックを持って準備した分 (issue #159)。
///
/// [`AddSubsystemPlan`] と同じく、相手への問い合わせ ([`AddMastersystemPlan::negotiate`]) はロックを外して行う。
pub(crate) struct AddMastersystemPlan {
    profile: Value,
    uuid_value: Option<Value>,
    bp: Arc<RwLock<dyn BrokerProxy>>,
    my_uuid: Uuid,
    /// 自分が持っているブローカーの識別子
    my_broker_ids: Vec<String>,
}

impl AddMastersystemPlan {
    /// UUID が渡されていなければ、相手に自分をサブシステムとして登録させてから相手の UUID を得る。
    pub(super) fn negotiate(&self) -> JuizResult<Uuid> {
        let uuid_value: Value = match &self.uuid_value {
            Some(v) => {
                log::debug!(
                    "【system_add_mastersystem】引数profileにuuid({v:})が含まれていました。"
                );
                v.clone()
            }
            None => {
                // サブシステムは未登録とみなしてUUIDを取得する
                log::debug!("【system_add_mastersystem】引数にuuidが含まれていません。これはアプリケーションから呼ばれた最初のリクエストと判断し、サブシステムに対してリクエストを送ります。");
                let mut b = juiz_write(&self.bp)?;
                let bprof = b.profile_full()?;
                let broker_type_name = get_str(&bprof, "type_name")?;
                // 相手のブローカーと同じ種類の自分のブローカー。無ければ相手は自分に繋ぎ返せない
                let idstruct: IdentifierStruct = self
                    .my_broker_ids
                    .iter()
                    .filter_map(|x| IdentifierStruct::from_broker_identifier(x).ok())
                    .find(|idstruct| idstruct.broker_type_name == broker_type_name)
                    .ok_or_else(|| {
                        anyhow!(JuizError::InvalidArgumentError {
                            message: format!("system_add_mastersystem() failed. This system has no broker of type ({broker_type_name})")
                        })
                    })?;
                log::debug!("【system_add_mastersystem】broker は{idstruct:?}");

                let broker_name = idstruct.object_name;
                let request = jvalue!({
                "mastersystem": {
                    "uuid": self.my_uuid.to_string(),
                    "type_name": broker_type_name,
                    "name": broker_name,
                }});
                log::debug!("【system_add_mastersystem】BrokerProxy({bprof:}).system_add_subsystem({request:})を呼びます");
                let r = match b.system_add_subsystem(request) {
                    Ok(r) => Ok(r),
                    Err(e) => {
                        log::error!("【system_add_mastersystem】system_add_subsystem()が失敗。エラーは({e:?})");
                        Err(e)
                    }
                }?;
                log::debug!("【system_add_mastersystem】BrokerProxy.system_add_subsystem()が成功。結果は{r:}。再度UUIDを取得します。");
                b.system_uuid()?
            }
        };
        let uuid = parse_uuid_value(&uuid_value)?;
        let uuid_str = uuid.to_string();
        log::debug!("【system_add_mastersystem】UUID({uuid_str})の取得に成功しました。");
        Ok(uuid)
    }
}

impl CoreBroker {
    /// サブシステムの追加の準備。相手には問い合わせない。
    pub(super) fn prepare_add_subsystem(&self, profile: Value) -> JuizResult<AddSubsystemPlan> {
        // 相手方のBrokerProxyを作成し、相手のUUIDが渡されていればそれを使う。
        let (confirmation_request, uuid_value, bp) = match get_hashmap(&profile)?
            .get("mastersystem")
        {
            Some(msv) => {
                log::debug!("【system_add_subsystem】渡されたprofileにmastersystem情報({msv:})が含まれていました。BrokerProxyを作成します。");
                let bp = self.system_store.create_broker_proxy(self.worker(), &msv)?;
                match msv.get("uuid") {
                    Some(v) => Ok((true, Some(v.clone()), bp)),
                    None => {
                        log::error!("【system_add_subsystem】UUID取得に失敗しました。");
                        Err(anyhow!(JuizError::InvalidArgumentError {
                            message: "system_add_subsystem failed".to_owned()
                        }))
                    }
                }
            }
            None => {
                let bp = self
                    .system_store
                    .create_broker_proxy(self.worker(), &profile)?;
                Ok((false, None, bp))
            }
        }?;
        let my_brokers = self
            .worker()
            .store()
            .brokers_profile_full()?
            .iter()
            .map(|prof| (prof.type_name.clone(), prof.name.clone()))
            .collect();
        Ok(AddSubsystemPlan {
            profile,
            confirmation_request,
            uuid_value,
            bp,
            my_uuid: self.system_store.uuid()?,
            my_brokers,
        })
    }

    /// uuid のサブシステムが登録済みならエラー。
    pub(super) fn check_subsystem_not_registered(&self, uuid: &Uuid) -> JuizResult<()> {
        for subsystem_proxy in self.subsystem_proxies.iter() {
            if uuid == subsystem_proxy.uuid() {
                log::error!(
                    "system_add_subsystem failed. Subsystem(uuid={uuid}) has already added."
                );
                return Err(anyhow!(JuizError::ObjectAlreadyRegisteredError {
                    message: format!(
                        "system_add_subsystem failed. Subsystem(uuid={uuid}) has already added."
                    )
                }));
            }
        }
        Ok(())
    }

    /// サブシステムの追加の仕上げ。相手には問い合わせない。
    pub(super) fn finish_add_subsystem(
        &mut self,
        plan: &AddSubsystemPlan,
        uuid: Uuid,
    ) -> JuizResult<()> {
        // 問い合わせている間に同じサブシステムが登録されていないか確かめ直す
        self.check_subsystem_not_registered(&uuid)?;
        self.worker_mut()
            .store_mut()
            .broker_proxies
            .register(plan.bp.clone())?; // 作った相手方のBrokerProxyを自分に登録しておく
                                         // 同じアドレスのサブシステムが別の UUID で登録済みなら、それは止まって再起動する前の古いものなので外す。
                                         // 残すと一覧などの再帰的な問い合わせで同じサブシステムに 2 回問い合わせてしまう (issue #60)
        let new_bp_id = juiz_borrow(&plan.bp)?.identifier();
        self.subsystem_proxies.retain(|ssp| {
            let same_address = juiz_borrow(&ssp.broker_proxy())
                .map(|b| b.identifier() == new_bp_id)
                .unwrap_or(false);
            if same_address {
                log::info!(
                    "Subsystem(uuid={}) at the same address ({new_bp_id}) is replaced by Subsystem(uuid={uuid}).",
                    ssp.uuid()
                );
            }
            !same_address
        });
        // 最後にサブシステムのProxyを登録しておく。
        self.subsystem_proxies
            .push(SubSystemProxy::new(uuid, plan.bp.clone())?);
        log::info!(
            "In system_add_subsystem({}) successfully exit",
            plan.profile
        );
        Ok(())
    }

    /// マスターシステムの追加の準備。相手には問い合わせない。
    pub(super) fn prepare_add_mastersystem(
        &self,
        profile: Value,
    ) -> JuizResult<AddMastersystemPlan> {
        // まずは渡されたプロファイルを確認して、BrokerProxyへの参照を得る。
        let bp = match profile.as_object() {
            Some(prof_obj) => {
                match prof_obj.get("subsystem") {
                    Some(subsystem_value) => {
                        let broker_name = obj_get_str(subsystem_value, "broker_name")?;
                        let broker_type = obj_get_str(subsystem_value, "broker_type")?;
                        let id_str = IdentifierStruct::new_broker(broker_type, broker_name);
                        // 与えられたサブシステムのプロファイルが良好なので、brokerProxyを必要ならば作る関数を呼ぶ。
                        log::debug!("【system_add_mastersystem】profileに従ってBroker(broker_type={broker_type}, broker_name={broker_name}) を作成します。");
                        self.system_store
                            .create_broker_proxy(self.worker(), &id_str.to_broker_manifest())
                    }
                    None => {
                        log::error!(
                            "【system_add_mastersystem】引数profileにsubsystem情報がありません。"
                        );
                        Err(anyhow!(JuizError::InvalidIdentifierError {
                            message: "".to_owned()
                        }))
                    }
                }
            }
            None => {
                // そもそも渡されたValue型の値がobject型ではない。
                log::error!("【system_add_mastersystem】引数profileがobject型ではありません。");
                Err(anyhow!(JuizError::ValueIsNotObjectError {
                    value: profile.clone()
                }))
            }
        }?;
        // 渡されたプロファイルの中にuuidが含まれていたらそれを使う。なければ negotiate で取ってくる。
        let uuid_value = obj_get_obj(&profile, "subsystem")?.get("uuid").cloned();
        Ok(AddMastersystemPlan {
            uuid_value,
            bp,
            my_uuid: self.system_store.uuid()?,
            my_broker_ids: self.broker_list(false)?,
            profile,
        })
    }

    /// マスターシステムの追加の仕上げ。相手には問い合わせない。
    pub(super) fn finish_add_mastersystem(
        &mut self,
        plan: &AddMastersystemPlan,
        uuid: Uuid,
    ) -> JuizResult<()> {
        self.worker_mut()
            .store_mut()
            .broker_proxies
            .register(plan.bp.clone())?;
        log::info!(
            "mastersystem(uuid={uuid})を登録しました。マスターシステムのproxyを登録します。"
        );
        // 星形につなぐと複数の System がこちらを subsystem にするので、マスターシステムは足していく (issue #478)。
        // 同じ UUID のもの (つなぎ直し) と、同じアドレスに別の UUID で残っているもの (止まって再起動する前の古いもの、
        // issue #60 と同じ) は置き換える
        let new_bp_id = juiz_borrow(&plan.bp)?.identifier();
        self.master_system_proxies.retain(|m| {
            let same = m.uuid() == &uuid
                || juiz_borrow(&m.broker_proxy())
                    .map(|b| b.identifier() == new_bp_id)
                    .unwrap_or(false);
            if same {
                log::info!(
                    "Mastersystem(uuid={}) at {new_bp_id} is replaced by Mastersystem(uuid={uuid}).",
                    m.uuid()
                );
            }
            !same
        });
        self.master_system_proxies
            .push(SubSystemProxy::new(uuid, plan.bp.clone())?);
        Ok(())
    }
}

impl CoreBroker {
    /// サブシステムの追加 (自分のロックを持ったまま)
    ///
    /// 自分のロックを持ったまま相手に問い合わせることになるので、HTTP などから呼ぶときは
    /// ロックを外して問い合わせる [`CoreBrokerPtr::system_add_subsystem`] を使う (issue #159)。
    pub(super) fn add_subsystem_holding_lock(&mut self, profile: Value) -> JuizResult<Value> {
        let plan = self.prepare_add_subsystem(profile)?;
        let uuid = plan.query_uuid()?;
        self.check_subsystem_not_registered(&uuid)?;
        plan.negotiate()?;
        self.finish_add_subsystem(&plan, uuid)?;
        Ok(plan.profile)
    }

    /// マスターシステムの追加 (自分のロックを持ったまま)
    ///
    /// [`CoreBroker::system_add_subsystem`] と同じく、HTTP などから呼ぶときは
    /// [`CoreBrokerPtr::system_add_mastersystem`] を使う (issue #159)。
    pub(super) fn add_mastersystem_holding_lock(&mut self, profile: Value) -> JuizResult<Value> {
        let plan = self.prepare_add_mastersystem(profile)?;
        let uuid = plan.negotiate()?;
        self.finish_add_mastersystem(&plan, uuid)?;
        Ok(plan.profile)
    }

    /// サブシステムの登録を外す (issue #303)
    ///
    /// subsystems の一覧・マスターシステム・各 Topic の転送先から外し、そのために作った BrokerProxy も
    /// ほかで使っていなければ外す。どこにも登録されていない UUID ならエラー。
    pub(super) fn remove_subsystem(&mut self, uuid: Uuid) -> JuizResult<Value> {
        // その System から取り込んでいた写しを消す。Transform は残す (transformations.md §19.6)
        if let Err(e) = self
            .transformations()
            .remove_remote_system(&uuid.to_string())
        {
            log::error!("dropping replicas of System({uuid}) failed: {e}");
        }
        let mut removed: Vec<SubSystemProxy> = Vec::new();
        if let Some(index) = self
            .subsystem_proxies
            .iter()
            .position(|ssp| ssp.uuid() == &uuid)
        {
            removed.push(self.subsystem_proxies.remove(index));
        }
        // juiz run のアプリのように相手が conf の subsystems にこちらを書いてつないだときは、
        // こちらは相手をマスターシステムとして登録しているので、そちらも外す
        if let Some(index) = self
            .master_system_proxies
            .iter()
            .position(|m| m.uuid() == &uuid)
        {
            removed.push(self.master_system_proxies.remove(index));
        }
        // Topic の転送先はいつも探す (サブシステムでもマスターシステムでもない System が残っていることもある)
        let mut removed_from_topics = Vec::new();
        for (name, topic) in self.worker().store().topics.iter() {
            if let Some(ssp) = topic.remove_subscriber_subsystem(&uuid)? {
                log::debug!("Topic({name}): System(uuid={uuid}) is removed from the destinations.");
                removed_from_topics.push(ssp);
            }
        }
        if removed.is_empty() && removed_from_topics.is_empty() {
            log::debug!("system_remove_subsystem: System(uuid={uuid}) is not registered.");
            return Err(anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: format!("subsystem({uuid})")
            }));
        }
        let profile = removed
            .first()
            .and_then(|ssp| ssp.profile_full().ok())
            .unwrap_or(Value::Null);
        // BrokerProxy は、同じ相手を指すサブシステムやマスターシステムが残っていなければ外す
        for ssp in removed.iter().chain(removed_from_topics.iter()) {
            let bp_id = juiz_borrow(&ssp.broker_proxy())?.identifier().clone();
            let still_used = self.connected_systems().any(|other| {
                juiz_borrow(&other.broker_proxy())
                    .map(|b| *b.identifier() == bp_id)
                    .unwrap_or(false)
            });
            if !still_used {
                self.worker()
                    .store()
                    .broker_proxies
                    .deregister_by_id(&bp_id);
            }
        }
        log::info!("System(uuid={uuid}) is removed from subsystems / mastersystem.");
        Ok(jvalue!({"uuid": uuid.to_string(), "broker_proxy": profile}))
    }
}
