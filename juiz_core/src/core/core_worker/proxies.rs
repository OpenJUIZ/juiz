//! ほかの System にあるものへの Proxy と、ブローカーの名前の解決 (issue #749 で core_worker.rs から分けた)

use std::sync::{Arc, Mutex, RwLock};

use juiz_sdk::anyhow::anyhow;
use juiz_sdk::manifests::ContainerIdentifier;
use juiz_sdk::identifier::ProcessIdentifier;

use super::CoreWorker;
use crate::containers::ContainerProxy;
use crate::ecs::{
    execution_context_control::ExecutionContextControl,
    execution_context_proxy::ExecutionContextProxy,
};
use crate::prelude::*;

impl CoreWorker {
    /// ブローカーの種類が `name` なら、名前をこの機械の登録で引き、実際のブローカーの種類と名前にする
    /// (docs/spec/naming.md §9.1)。`name` でなければそのまま返す。
    ///
    /// 同じ名前の解決結果は使い回す。相手のプロセスがいなくなっていれば引き直す。
    pub fn resolve_broker_name(
        &self,
        broker_type_name: &str,
        broker_name: &str,
    ) -> JuizResult<(String, String)> {
        if broker_type_name != crate::naming::NAME_SCHEME {
            return Ok((broker_type_name.to_owned(), broker_name.to_owned()));
        }
        if let Ok(cache) = self.name_cache.lock() {
            if let Some((pid, t, n)) = cache.get(broker_name) {
                if crate::naming::pid_alive(*pid) {
                    return Ok((t.clone(), n.clone()));
                }
            }
        }
        let spec = crate::naming::NameSpec::parse_broker_name(broker_name)?;
        let (probe, kinds) = &self.naming_probe;
        // conf の option.naming.peers と JUIZ_NAMING_PEERS (docs/spec/naming.md §12)
        let peers = crate::naming::peers::peers_of_manifest(self.store().manifest_ref());
        let resolved = spec.resolve(probe.as_ref(), kinds, &peers)?;
        let (t, n) = resolved.type_and_name();
        log::info!("name://{broker_name} is resolved to {}", resolved.url);
        // 別の機械の pid はこの機械では確かめられないので、使い回すのは同じ機械の候補だけ
        if resolved.candidate.place.is_remote() {
            return Ok((t, n));
        }
        if let Ok(mut cache) = self.name_cache.lock() {
            cache.insert(
                broker_name.to_owned(),
                (resolved.candidate.registration.pid, t.clone(), n.clone()),
            );
        }
        Ok((t, n))
    }

    /// ID のブローカーの部分が `name://…` なら解決する。ID にはクエリ (`?ns=`・`?type=`) を書けない (§9.1)
    pub(super) fn resolve_id_broker(
        &self,
        broker_type_name: &str,
        broker_name: &str,
    ) -> JuizResult<Option<(String, String)>> {
        if broker_type_name != crate::naming::NAME_SCHEME {
            return Ok(None);
        }
        if broker_name.contains('?') {
            return Err(anyhow!(JuizError::InvalidIdentifierError {
                message: format!(
                    "name://{broker_name} can not have a query in an ID. Connect with the name in 'subsystems' and write the ID with the URL of the broker"
                )
            }));
        }
        self.resolve_broker_name(broker_type_name, broker_name)
            .map(Some)
    }

    pub fn process_proxy(
        &self,
        identifier: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        log::trace!("process_proxy({identifier}) called");
        if identifier.broker_name == "core" && identifier.broker_type_name == "core" {
            return self.process(identifier, create_when_not_found);
        }
        if let Some((t, n)) =
            self.resolve_id_broker(&identifier.broker_type_name, &identifier.broker_name)?
        {
            let mut id = identifier.clone();
            id.broker_type_name = t;
            id.broker_name = n;
            return self.process_proxy(&id, create_when_not_found);
        }
        let broker_proxy = self.broker_proxy(
            &identifier.broker_type_name,
            &identifier.broker_name,
            create_when_not_found,
        )?;
        Ok(ProcessProxy::new(
            JuizObjectClass::Process("process_proxy"),
            identifier.clone(),
            broker_proxy,
        )?)
    }

    /// BrokerProxyを作成、もしくはキャッシュから読み出す
    ///
    /// # Arguments
    /// * `broker_type_name` -
    /// * `broker_name` -
    /// * `create_when_not_found ` -
    ///
    pub fn broker_proxy(
        &self,
        broker_type_name: &str,
        broker_name: &str,
        create_when_not_found: bool,
    ) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        log::trace!("broker_proxy({broker_type_name}, {broker_name}, {create_when_not_found})が呼ばれました。");
        // 名前で指したつなぎ先は、この機械の登録で引いた実際のブローカーにする (docs/spec/naming.md §9.1)
        if broker_type_name == crate::naming::NAME_SCHEME {
            let (t, n) = self.resolve_broker_name(broker_type_name, broker_name)?;
            return self.broker_proxy(&t, &n, create_when_not_found);
        }
        let mut type_name = broker_type_name;
        if type_name == "core" {
            type_name = "local";
        }

        // 登録時の識別子 (ObjectCore が JuizObjectClass::BrokerProxy から作る
        // core://core/broker_proxy/<name>::<type>) と同じ形で探す (issue #50)
        let identifier =
            "core://core/broker_proxy/".to_string() + broker_name + "::" + broker_type_name;
        log::debug!("【broker_proxy】broker_proxy({identifier})を探しています。");
        match self
            .store()
            .broker_proxies
            .get_with_error_ignore(&identifier)
        {
            Ok(bp) => return Ok(bp),
            Err(_) => {}
        };

        if !create_when_not_found {
            log::error!(
                "broker_proxy({broker_type_name}, {broker_name}) can not find broker_proxy."
            );
            return Err(anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: identifier
            }));
        }

        log::debug!("【broker_proxy】BrokerProxy(broker_type_name={broker_type_name}, broker_name={broker_name})が見つかりません。BrokerProxyを作成します。");
        let manifest = jvalue!({
            "type_name": type_name,
            "name": broker_name
        });
        let bf = self
            .store()
            .broker_proxies
            .factory(type_name)
            .cloned()
            .or_else(|e| {
                // conf のプラグインにも組み込みにも無い種類は、置き場所から読む (broker-plugin-abi.md §6.4 の 3)
                match crate::brokers::installed::load_installed_broker(type_name)? {
                    Some(entry) => Ok(crate::brokers::cabi::cabi_broker_proxy_factory(entry)),
                    None => Err(e),
                }
            })
            .or_else(|e| {
                // juiz broker install やプラグインで足せる種類 (zenoh など) なら案内を付ける (docs/spec/broker-plugin-abi.md §6.4)
                let e = match e.downcast_ref::<JuizError>() {
                    Some(JuizError::FactoryCanNotFoundError { .. }) => {
                        crate::brokers::builtin_broker_factories::broker_factory_not_found(
                            type_name,
                            JuizError::FactoryCanNotFoundError {
                                type_name: type_name.to_owned(),
                            },
                        )
                    }
                    _ => e,
                };
                log::error!(
                    "creating BrokerProxyFactory(type_name={type_name}) failed. Error ({e})"
                );
                Err(e)
            })?;
        let bp = juiz_lock(&bf)?
            .create_broker_proxy(self, manifest)
            .or_else(|e| {
                log::error!("creating BrokerProxy(type_name={type_name}) failed. Error ({e})");
                Err(e)
            })?;
        log::debug!("【broker_proxy】BrokerProxy(broker_type_name={broker_type_name}, broker_name={broker_name})の作成に成功しました。");
        self.store().broker_proxies.register(bp.clone())?;
        Ok(bp)
    }

    pub fn broker_proxy_from_manifest(
        &mut self,
        manifest: &Value,
        create_when_not_found: bool,
    ) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
        let mut type_name = obj_get_str(manifest, "type_name")?;
        if type_name == "core" {
            type_name = "local";
        }

        let name = match obj_get_str(manifest, "name") {
            Ok(name) => name.to_string(),
            Err(_) => {
                let counter = 0;
                type_name.to_string() + counter.to_string().as_str()
            }
        };
        self.broker_proxy(type_name, name.as_str(), create_when_not_found)
    }

    pub fn container_proxy(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerPtr> {
        log::info!("CoreBroker::container_proxy({identifier}) called");
        if identifier.broker_name == "core" && identifier.broker_type_name == "core" {
            return self.container(identifier);
        }
        if let Some((t, n)) =
            self.resolve_id_broker(&identifier.broker_type_name, &identifier.broker_name)?
        {
            let mut id = identifier.clone();
            id.broker_type_name = t;
            id.broker_name = n;
            return self.container_proxy(&id);
        }
        let broker_proxy =
            self.broker_proxy(&identifier.broker_type_name, &identifier.broker_name, false)?;
        Ok(ContainerPtr::new(ContainerProxy::new(
            JuizObjectClass::Container("ContainerProxy"),
            identifier.clone(),
            broker_proxy,
        )?))
    }

    pub fn container_process_proxy(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> JuizResult<ProcessPtr> {
        if identifier.broker_name == "core" && identifier.broker_type_name == "core" {
            return self.container_process(identifier);
        }
        if let Some((t, n)) =
            self.resolve_id_broker(&identifier.broker_type_name, &identifier.broker_name)?
        {
            let mut id = identifier.clone();
            id.broker_type_name = t;
            id.broker_name = n;
            return self.container_process_proxy(&id);
        }
        let broker_proxy =
            self.broker_proxy(&identifier.broker_type_name, &identifier.broker_name, false)?;
        Ok(ProcessProxy::new(
            JuizObjectClass::ContainerProcess("ProcessProxy"),
            identifier.clone(),
            broker_proxy,
        )?)
    }

    pub fn any_process_proxy(
        &mut self,
        identifier_ref: &ProcessIdentifier,
        create_when_not_found: bool,
    ) -> JuizResult<ProcessPtr> {
        log::trace!("CoreBroker::any_process_proxy({identifier_ref}) called");
        let mut identifier = identifier_ref.clone();
        // 別の System の ContainerProcess は、Process の Proxy にすると push・apply が相手に届かない (issue #775)
        if identifier.broker_type_name != "core" && identifier.class_name == "container_process" {
            self.broker_proxy(
                &identifier.broker_type_name,
                &identifier.broker_name,
                create_when_not_found,
            )?;
            return self.container_process_proxy(&identifier);
        }
        identifier.class_name = "process".to_owned();
        let p = self.process_proxy(&identifier, create_when_not_found);
        if p.is_ok() {
            return p;
        }
        identifier.class_name = "container_process".to_owned();
        self.container_process_proxy(&identifier)
    }

    pub fn ec_proxy(
        &mut self,
        identifier: &Identifier,
    ) -> JuizResult<Arc<Mutex<dyn ExecutionContextControl>>> {
        log::info!("CoreBroker::ec_proxy({identifier}) called");
        let id_struct = IdentifierStruct::try_from(identifier.clone())?;
        if id_struct.broker_name == "core" && id_struct.broker_type_name == "core" {
            return self.ec(identifier);
        }
        if let Some((t, n)) =
            self.resolve_id_broker(&id_struct.broker_type_name, &id_struct.broker_name)?
        {
            let prefix = format!("{}://{}", id_struct.broker_type_name, id_struct.broker_name);
            let id = match identifier.strip_prefix(&prefix) {
                Some(rest) => format!("{t}://{n}{rest}"),
                None => identifier.clone(),
            };
            return self.ec_proxy(&id);
        }
        let broker_proxy =
            self.broker_proxy(&id_struct.broker_type_name, &id_struct.broker_name, false)?;
        Ok(ExecutionContextProxy::new(
            JuizObjectClass::ExecutionContext("ExecutionContextProxy"),
            identifier,
            broker_proxy,
        )?)
    }
}
