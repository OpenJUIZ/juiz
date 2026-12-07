//! System の API (issue #749 で core_broker.rs から分けた)

use super::*;

impl SystemBrokerProxy for CoreBroker {
    fn system_profile(&self) -> JuizResult<Value> {
        log::trace!("【呼出】system_profile() called");
        let result = self.profile_full();
        result
    }

    fn system_walk_via(&self, via: &[Uuid]) -> JuizResult<Value> {
        log::trace!("【呼出】system_walk_via({via:?}) called");
        let my_uuid = self.my_uuid()?;
        let mut visited: Vec<Uuid> = via.to_vec();
        if !visited.contains(&my_uuid) {
            visited.push(my_uuid);
        }
        let mut children: Vec<Value> = Vec::new();
        for ssp in self.connected_systems() {
            if visited.contains(ssp.uuid()) {
                continue;
            }
            visited.push(ssp.uuid().clone());
            let bp = ssp.broker_proxy();
            let child = match juiz_borrow(&bp).and_then(|bp| bp.system_walk_via(&visited)) {
                Ok(tree) => {
                    crate::brokers::walk::collect_tree_uuids(&tree, &mut visited);
                    tree
                }
                Err(e) => {
                    // 答えない System や、system/walk の無い古い juiz は、下をたどらない葉にする
                    log::debug!("【system_walk_via】つながった System({ssp})の木を取得できませんでした。エラーは({e})");
                    jvalue!({ "uuid": ssp.uuid().to_string(), "children": [] })
                }
            };
            children.push(child);
        }
        Ok(jvalue!({ "uuid": my_uuid.to_string(), "children": children }))
    }

    fn system_profile_recursive_via(&self, via: &[Uuid]) -> JuizResult<Value> {
        log::trace!("【呼出】system_profile_recursive_via({via:?}) called");
        let mut v = self.profile_full()?;
        // この System が持つ接続。両端が別の System の接続は、両方の System に現れる
        let connections = self
            .worker()
            .connection_profile_list()?
            .into_iter()
            .map(|p| -> JuizResult<Value> {
                let id: ConnectionIdentifier = p.clone().into();
                let mut cv = serde_json::to_value(p)?;
                get_hashmap_mut(&mut cv)?
                    .insert("identifier".to_owned(), jvalue!(Into::<String>::into(id)));
                Ok(cv)
            })
            .collect::<JuizResult<Vec<Value>>>()?;
        // つながった System は、マスターシステムもサブシステムも中身を取りに行く (issue #559)。
        // 通ってきた System と、ここまでに中身を取った System には問い合わせない (輪で止まらないように)。
        // 取れなければ BrokerProxy の profile に error を添える
        let my_uuid = self.my_uuid()?;
        let mut visited: Vec<Uuid> = via.to_vec();
        if !visited.contains(&my_uuid) {
            visited.push(my_uuid);
        }
        let mut walk = |ssp: &SubSystemProxy| -> JuizResult<Value> {
            let bp = ssp.broker_proxy();
            let bp = juiz_borrow(&bp)?;
            let proxy_profile = bp.profile_full()?;
            if visited.contains(ssp.uuid()) {
                return obj_merge(
                    proxy_profile,
                    &jvalue!({ "visited": true, "system_uuid": ssp.uuid().to_string() }),
                );
            }
            visited.push(ssp.uuid().clone());
            Ok(match bp.system_profile_recursive_via(&visited) {
                Ok(mut sub) => {
                    crate::brokers::walk::collect_system_uuids(&sub, &mut visited);
                    get_hashmap_mut(&mut sub)?.insert("broker_proxy".to_owned(), proxy_profile);
                    sub
                }
                Err(e) => {
                    log::error!("【system_profile_recursive】つながった System({ssp})の profile を取得できませんでした。エラーは({e})");
                    obj_merge(
                        proxy_profile,
                        &jvalue!({ "error": e.to_string(), "system_uuid": ssp.uuid().to_string() }),
                    )?
                }
            })
        };
        let masters = self
            .master_system_proxies
            .iter()
            .map(&mut walk)
            .collect::<JuizResult<Vec<Value>>>()?;
        let subsystems = self
            .subsystem_proxies
            .iter()
            .map(&mut walk)
            .collect::<JuizResult<Vec<Value>>>()?;
        let map = get_hashmap_mut(&mut v)?;
        map.insert("connections".to_owned(), connections.into());
        map.insert("mastersystem".to_owned(), masters.into());
        map.insert("subsystems".to_owned(), subsystems.into());
        Ok(v)
    }

    fn system_filesystem_list(&self, path_buf: PathBuf) -> JuizResult<Value> {
        log::trace!("【呼出】system_filesystem_list({path_buf:?})");
        if path_buf.is_relative() {
            let cwd = std::env::current_dir()?;
            let mut entries = std::fs::read_dir(path_buf.clone())?
                .map(|res| {
                    res.map(|e| {
                        jvalue!({
                            "path": cwd.join(e.path()).to_string_lossy(),
                            "is_dir": e.path().is_dir()
                        })
                    })
                    .unwrap_or_else(|_| jvalue!("Error"))
                })
                .collect::<Vec<Value>>();
            entries.push(jvalue!({
                "is_dir": true,
                "path": std::env::current_dir()?.join(path_buf)
            }));
            Ok(entries.into())
        } else {
            let entries = std::fs::read_dir(path_buf.clone())?
                .map(|res| {
                    res.map(|e| {
                        jvalue!({
                            "path": e.path().to_string_lossy(),
                            "is_dir": e.path().is_dir()
                        })
                    })
                    .unwrap_or_else(|_| jvalue!("Error"))
                })
                .collect::<Vec<Value>>();
            Ok(entries.into())
        }
    }

    /// サブシステムの追加
    ///
    /// 自分のロックを持ったまま相手に問い合わせることになるので、HTTP などから呼ぶときは
    /// ロックを外して問い合わせる [`CoreBrokerPtr::system_add_subsystem`] を使う (issue #159)。
    fn system_add_subsystem(&mut self, profile: Value) -> JuizResult<Value> {
        log::trace!("【呼出】system_add_subsystem({profile})");
        self.add_subsystem_holding_lock(profile)
    }

    fn system_uuid(&self) -> JuizResult<Value> {
        Ok(jvalue!(self.system_store.uuid()?.to_string()))
    }

    /// マスターシステムの追加
    ///
    /// [`CoreBroker::system_add_subsystem`] と同じく、HTTP などから呼ぶときは
    /// [`CoreBrokerPtr::system_add_mastersystem`] を使う (issue #159)。
    fn system_add_mastersystem(&mut self, profile: Value) -> JuizResult<Value> {
        log::trace!("【呼出】system_add_mastersystem({profile})");
        self.add_mastersystem_holding_lock(profile)
    }

    /// サブシステムの登録を外す (issue #303)。[`CoreBroker::remove_subsystem`] を参照
    fn system_remove_subsystem(&mut self, uuid: Uuid) -> JuizResult<Value> {
        log::trace!("【呼出】system_remove_subsystem({uuid})");
        self.remove_subsystem(uuid)
    }

    fn system_load_process(&mut self, language: String, filepath: String) -> JuizResult<Value> {
        log::trace!("【呼出】system_load_process({language}, {filepath})");
        self.worker_mut().load_process_factory(language, filepath)
    }

    fn system_load_container(&mut self, language: String, filepath: String) -> JuizResult<Value> {
        log::trace!("【呼出】system_load_container({language}, {filepath})");
        self.worker_mut().load_container_factory(language, filepath)
    }

    fn system_load_container_process(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        log::trace!("【呼出】system_load_container_process({language}, {filepath})");
        self.worker_mut()
            .load_container_process_factory(language, filepath)
    }

    fn system_load_component(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<ComponentManifest> {
        log::trace!("【呼出】system_load_component({language}, {filepath})");
        self.worker_mut().load_component(language, filepath)
    }
}
