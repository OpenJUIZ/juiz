use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
};

use juiz_sdk::geometry::{Pose, PoseStamped, Quaternion, Vector3};
use juiz_sdk::manifests::{PoseListenerManifest, TransformManifest};
use crate::transformations::api_types::{AnchorUpdated, PoseListenerProfile, TransformProfile, TransformTreeNode};
use juiz_sdk::{
    anyhow::anyhow,
    identifier::ConnectionIdentifier,
    connections::{ConnectionManifest, ConnectionProfile},
    manifests::ContainerIdentifier,
    manifests::{CompositeManifest, ContainerProfile, ProcessProfile},
    identifier::ProcessIdentifier,
    identifier::TopicIdentifier,
};
use uuid::Uuid;

use crate::brokers::{
    broker_proxy::{
        BrokerBrokerProxy, CompositeBrokerProxy, ConnectionBrokerProxy, ContainerBrokerProxy,
        ContainerProcessBrokerProxy, ExecutionContextBrokerProxy, ProcessBrokerProxy,
        SystemBrokerProxy, TransformationsBrokerProxy, TypeBrokerProxy,
    },
    BrokerProxy,
};
use crate::{brokers::broker_proxy::TopicBrokerProxy, prelude::*};

use super::api::{self, ApiSpec, CrudOp};

pub trait CRUDBrokerProxy: Send + Sync {
    fn create(
        &self,
        class_name: &str,
        function_name: &str,
        payload: Value,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr>;
    fn delete(
        &self,
        class_name: &str,
        function_name: &str,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr>;
    fn read(
        &self,
        class_name: &str,
        function_name: &str,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr>;
    fn update(
        &self,
        class_name: &str,
        function_name: &str,
        payload: CapsuleMap,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr>;

    /// Topic の push で共有メモリ (B) を使えるか (IPC だけ)
    fn supports_shared_memory(&self) -> bool {
        false
    }

    /// 共有メモリに書いた本体の場所を送る Topic の push (update / topic / push)。param は topic_name など
    ///
    /// vtable を juiz_core の feature によらず同じにするため、feature "ipc-broker" がなくても宣言する (issue #450)
    fn topic_push_shared(
        &self,
        _push: &crate::topics::shared_memory::SharedPush,
        _param: HashMap<String, String>,
    ) -> JuizResult<()> {
        Err(anyhow!(
            "topic_push_shared is not supported by this broker proxy"
        ))
    }
}

pub struct CRUDBrokerProxyAdapter {
    core: ObjectCore,
    broker: Box<dyn CRUDBrokerProxy>,
    /// 相手が `*/profile` を持たない古い juiz と分かったら true。以後は `*/profile_full` を呼ぶ
    legacy_profile: AtomicBool,
}

/// 応答のカプセルから値をそのまま取り出す。
///
/// capsule_to_value は値を `{"__value__": ..., "__option__": ...}` で包むので、
/// プロファイルなどの型にデシリアライズする値にはこちらを使う (issue #19)。
/// Value を返す API もすべてこちらを使い、どのブローカーでも core と同じく包まずに返す (issue #532)
fn capsule_value(capsule: CapsulePtr) -> JuizResult<Value> {
    capsule.extract_value()
}

/// 表の行と要求が合っているか (デバッグビルドだけ)
fn check_request(api: &ApiSpec, op: CrudOp, param: &HashMap<String, String>) {
    debug_assert_eq!(api.op, op, "{} is not a {} API", api.path(), op.as_str());
    debug_assert!(
        param.keys().all(|k| api.accepts_param(k)),
        "{} does not take params {:?} (table: {:?})",
        api.path(),
        param.keys().collect::<Vec<_>>(),
        api.params
    );
}

/// create の payload (オブジェクトの Value) を CapsuleMap にする。
/// `{"__map__": ..., "__param__": ...}` の形 (container_create など) なら中身を取り出す (HTTP の POST と同じ)。
/// フレームやチャンネルで CapsuleMap を送るブローカー (IPC・C ABI・local) が使う
pub(crate) fn payload_to_map(payload: Value) -> JuizResult<CapsuleMap> {
    match payload {
        Value::Null => Ok(CapsuleMap::new()),
        v @ Value::Object(_) => CapsuleMap::try_from(v),
        v => Err(anyhow!(JuizError::InvalidValueError {
            message: format!("create payload must be an object ({v})")
        })),
    }
}

fn param(param_map: &[(&str, &str)]) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    for (k, v) in param_map.iter() {
        map.insert((*k).to_owned(), (*v).to_owned());
    }
    map
}

impl CRUDBrokerProxyAdapter {
    /// 表の行 `api` の `profile` を読む。相手が古い juiz で `profile` が無ければ `profile_full` を呼び直す
    /// (docs/spec/manifest-profile.md §7 の 4)。古いと分かった相手には、以後はじめから `profile_full` を呼ぶ
    fn read_profile(
        &self,
        api: &'static ApiSpec,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        debug_assert_eq!(
            api.function,
            "profile",
            "{} is not a profile API",
            api.path()
        );
        if !self.legacy_profile.load(Ordering::Relaxed) {
            match self.send_read(api, param.clone()) {
                Err(e) if crate::brokers::broker_proxy::is_function_not_found(&e) => {
                    log::debug!(
                        "{}/profile is not found. Falling back to {}/{}",
                        api.class,
                        api.class,
                        api::LEGACY_PROFILE_FUNCTION
                    );
                    self.legacy_profile.store(true, Ordering::Relaxed);
                }
                r => return r,
            }
        }
        self.broker
            .read(api.class, api::LEGACY_PROFILE_FUNCTION, param)
    }

    // ---- 表の行で要求を送る (issue #746) ----
    // クラス名・関数名は表 (`brokers::crud::api`) から取る。種類が違う行を渡したり、表に無い
    // パラメータを付けたりしたら、デバッグビルドでは止める (テストで表とのずれに気づくため)

    fn send_create(
        &self,
        api: &'static ApiSpec,
        payload: Value,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        check_request(api, CrudOp::Create, &param);
        self.broker.create(api.class, api.function, payload, param)
    }

    fn send_read(
        &self,
        api: &'static ApiSpec,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        check_request(api, CrudOp::Read, &param);
        self.broker.read(api.class, api.function, param)
    }

    fn send_update(
        &self,
        api: &'static ApiSpec,
        args: CapsuleMap,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        check_request(api, CrudOp::Update, &param);
        self.broker.update(api.class, api.function, args, param)
    }

    fn send_delete(
        &self,
        api: &'static ApiSpec,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        check_request(api, CrudOp::Delete, &param);
        self.broker.delete(api.class, api.function, param)
    }

    pub fn new(
        impl_class_name: &'static str,
        type_name: &str,
        name: &str,
        broker_proxy: Box<dyn CRUDBrokerProxy>,
    ) -> JuizResult<Arc<RwLock<CRUDBrokerProxyAdapter>>> {
        Ok(Arc::new(RwLock::new(CRUDBrokerProxyAdapter {
            core: ObjectCore::create(
                JuizObjectClass::BrokerProxy(impl_class_name),
                type_name,
                name,
            ),
            broker: broker_proxy,
            legacy_profile: AtomicBool::new(false),
        })))
    }

    fn _convert_proccess_identifier_name(
        &self,
        mut id: ProcessIdentifier,
    ) -> JuizResult<ProcessIdentifier> {
        if id.broker_type_name == "core" {
            id.broker_type_name = self.type_name().to_owned();
            id.broker_name = self.name().to_owned();
        }
        Ok(id)
    }

    fn _convert_container_identifier_name(
        &self,
        mut id: ContainerIdentifier,
    ) -> JuizResult<ContainerIdentifier> {
        if id.broker_type_name == "core" {
            id.broker_type_name = self.type_name().to_owned();
            id.broker_name = self.name().to_owned();
        }
        Ok(id)
    }

    fn convert_identifier_name(&self, id: &Value) -> JuizResult<Value> {
        let id_str = id
            .as_str()
            .ok_or(anyhow!(JuizError::ValueIsNotStringError {}))?
            .to_owned();
        let mut id_struct = IdentifierStruct::try_from(id_str)?;
        if id_struct.broker_type_name == "core" {
            id_struct.broker_type_name = self.type_name().to_owned();
            id_struct.broker_name = self.name().to_owned();
        }
        Ok(id_struct.to_identifier().into())
    }

    fn _convert_identifier_names(&self, id_array: &Value) -> JuizResult<Value> {
        let mut ids: Vec<String> = Vec::new();
        for vid in get_array(id_array)?.iter() {
            let id = vid
                .as_str()
                .ok_or(anyhow!(JuizError::ValueIsNotStringError {}))?
                .to_owned();
            let mut id_struct = IdentifierStruct::try_from(id)?;
            if id_struct.broker_type_name == "core" {
                id_struct.broker_type_name = self.type_name().to_owned();
                id_struct.broker_name = self.name().to_owned();
            }
            ids.push(id_struct.into());
        }
        Ok(jvalue!(ids))
    }

    /// 応答のプロファイルの identifier を、このブローカープロキシを指す識別子に書き換える。
    ///
    /// 識別子を解析できないときは panic せずにエラーを返す (issue #35)
    fn modify_profile(&self, capsule: CapsulePtr) -> JuizResult<CapsulePtr> {
        let key_id = "identifier";
        capsule.lock_modify_as_value(|v| -> JuizResult<()> {
            let map = get_hashmap_mut(v)?;
            if let Some(id_value) = map.get(key_id) {
                let id = id_value
                    .as_str()
                    .ok_or(anyhow!(JuizError::ValueIsNotStringError {}))?
                    .to_owned();
                let mut id_struct = IdentifierStruct::try_from(id)?;
                id_struct.broker_name = self.name().to_owned();
                id_struct.broker_type_name = self.type_name().to_owned();
                let new_id: Identifier = id_struct.into();
                map.insert(key_id.to_owned(), jvalue!(new_id));
            }
            Ok(())
        })??;
        Ok(capsule)
    }
}

impl JuizObjectCoreHolder for CRUDBrokerProxyAdapter {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for CRUDBrokerProxyAdapter {}

impl ContainerProcessBrokerProxy for CRUDBrokerProxyAdapter {
    fn container_process_profile(&self, id: &ProcessIdentifier) -> JuizResult<ProcessProfile> {
        log::trace!("【呼出】container_process_profile({id})");
        let result = capsule_value(self.modify_profile(self.read_profile(
            &api::CONTAINER_PROCESS_PROFILE,
            param(&[("identifier", Into::<String>::into(id.clone()).as_str())]),
        )?)?);
        log::trace!("CRUDBrokerProxy.container_process_profile({id}) = {result:?}");
        Ok(serde_json::from_value(result?)?)
    }

    fn container_process_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ProcessIdentifier>> {
        log::trace!("【呼出】container_process_list({recursive})");
        // 通ってきた System も送る (issue #559)
        let param: HashMap<String, String> = crate::brokers::walk::list_params(recursive)
            .into_iter()
            .collect();
        let v = self.send_read(&api::CONTAINER_PROCESS_LIST, param)?;
        log::debug!("CRUDBrokerProxyAdapter::container_process_list() = {v:?}");
        let array_value = v
            .extract_value()?
            .as_array()
            .ok_or(JuizError::InvalidArgumentError {
                message: format!(
                    "crud_broker_proxy::container_process_list failed. Return value is not array."
                ),
            })?
            .clone();
        Ok(array_value
            .into_iter()
            .map(|v| serde_json::from_value(v))
            .collect::<serde_json::Result<Vec<ProcessIdentifier>>>()?)
    }

    fn container_process_call(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】container_process_call({id}, {args})");
        self.send_update(
            &api::CONTAINER_PROCESS_CALL,
            args,
            param(&[("identifier", id.to_string().as_str())]),
        )
    }

    fn container_process_call_partial(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】container_process_call_partial({id}, {args})");
        self.send_update(
            &api::CONTAINER_PROCESS_CALL_PARTIAL,
            args,
            param(&[("identifier", id.to_string().as_str())]),
        )
    }

    fn container_process_execute(&self, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】container_process_execute({id})");
        self.send_update(
            &api::CONTAINER_PROCESS_EXECUTE,
            CapsuleMap::new(),
            param(&[("identifier", id.to_string().as_str())]),
        )
    }

    fn container_process_create(
        &mut self,
        container_id: &ContainerIdentifier,
        manifest: &juiz_sdk::manifests::ProcessManifest,
    ) -> Result<ProcessProfile, juiz_sdk::anyhow::Error> {
        log::trace!("【呼出】container_process_create({container_id}, {manifest})");
        let value = capsule_value(self.send_create(
            &api::CONTAINER_PROCESS_CREATE,
            jvalue!({"__manifest__": serde_json::to_value(manifest)?}),
            param(&[("identifier", container_id.to_string().as_str())]),
        )?)?;
        Ok(serde_json::from_value(value)?)
    }

    fn container_process_destroy(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> Result<ProcessProfile, juiz_sdk::anyhow::Error> {
        log::trace!("【呼出】container_process_destroy({identifier})");
        let value = capsule_value(self.send_delete(
            &api::CONTAINER_PROCESS_DESTROY,
            param(&[("identifier", identifier.to_string().as_str())]),
        )?)?;
        Ok(serde_json::from_value(value)?)
    }

    fn container_process_p_apply(
        &mut self,
        id: &ProcessIdentifier,
        arg_name: &str,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        let mut map = CapsuleMap::new();
        map.insert("arg_name".to_owned(), jvalue!(arg_name).into());
        map.insert("value".to_owned(), value);
        self.send_update(
            &api::CONTAINER_PROCESS_P_APPLY,
            map,
            param(&[("identifier", id.to_string().as_str())]),
        )
    }

    fn container_process_openapi_spec(&self, identifier: &ProcessIdentifier) -> JuizResult<Value> {
        log::trace!("【呼出】container_process_openapi_spec({identifier})");
        capsule_value(
            self.send_read(
                &api::CONTAINER_PROCESS_OPENAPI_SPEC,
                param(&[(
                    "identifier",
                    Into::<String>::into(identifier.clone()).as_str(),
                )]),
            )
            .and_then(|v| {
                log::trace!("【完了】container_process_openapi_spec({identifier})");
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【エラー】container_process_openapi_spec({identifier})。エラーは ({e})"
                );
                Err(e)
            })?,
        )
    }
}

impl ContainerBrokerProxy for CRUDBrokerProxyAdapter {
    fn container_model_info(&self, identifier: &str) -> JuizResult<Value> {
        capsule_value(self.send_read(
            &api::CONTAINER_MODEL_INFO,
            param(&[("identifier", identifier)]),
        )?)
    }

    fn container_model(&self, identifier: &str) -> JuizResult<Value> {
        capsule_value(self.send_read(&api::CONTAINER_MODEL, param(&[("identifier", identifier)]))?)
    }

    fn container_set_model(&self, identifier: &str, model: &Value) -> JuizResult<Value> {
        let mut args = CapsuleMap::new();
        args.insert("model".to_owned(), model.clone().into());
        capsule_value(self.send_update(
            &api::CONTAINER_SET_MODEL,
            args,
            param(&[("identifier", identifier)]),
        )?)
    }

    fn container_profile(&self, id: &ContainerIdentifier) -> JuizResult<ContainerProfile> {
        let value = capsule_value(self.modify_profile(self.read_profile(
            &api::CONTAINER_PROFILE,
            param(&[("identifier", id.to_string().as_str())]),
        )?)?)?;
        Ok(serde_json::from_value(value)?)
    }

    fn container_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ContainerIdentifier>> {
        log::trace!("CRUDBrokerProxyAdapter::container_list({recursive}) called");
        // 通ってきた System も送る (issue #559)
        let param: HashMap<String, String> = crate::brokers::walk::list_params(recursive)
            .into_iter()
            .collect();
        let vs = self
            .send_read(&api::CONTAINER_LIST, param)?
            .extract_value()?;
        log::debug!("CRUDBrokerProxyAdapter::container_list() returns '{vs:?}'");
        Ok(vs
            .as_array()
            .ok_or(JuizError::InvalidArgumentError {
                message: format!(
                    "Invalid Result type for CRUD_broker_proxy.container_list(). Not array."
                ),
            })?
            .into_iter()
            .map(|v| serde_json::from_value(v.clone()))
            .collect::<serde_json::Result<Vec<ContainerIdentifier>>>()?)
    }

    fn container_create(
        &mut self,
        manifest: &ContainerManifest,
        mut args: CapsuleMap,
    ) -> JuizResult<ContainerProfile> {
        args.insert(
            "__manifest__".to_owned(),
            serde_json::to_value(manifest)?.into(),
        );
        let value = capsule_value(self.send_create(
            &api::CONTAINER_CREATE,
            args.try_into()?,
            HashMap::new(),
        )?)?;
        Ok(serde_json::from_value(value)?)
    }

    fn container_destroy(
        &mut self,
        identifier: &ContainerIdentifier,
    ) -> JuizResult<ContainerProfile> {
        let value = capsule_value(self.send_delete(
            &api::CONTAINER_DESTROY,
            param(&[("identifier", identifier.to_string().as_str())]),
        )?)?;
        Ok(serde_json::from_value(value)?)
    }
}

impl ProcessBrokerProxy for CRUDBrokerProxyAdapter {
    fn process_profile(&self, id: &ProcessIdentifier) -> JuizResult<ProcessProfile> {
        log::info!("CRUDBrokerProxy.process_profile({id}) called");
        let id_str: String = id.clone().into();
        let result_value = capsule_value(self.modify_profile(self.read_profile(
            &api::PROCESS_PROFILE,
            param(&[("identifier", id_str.as_str())]),
        )?)?)?;
        log::trace!("CRUDBrokerProxy.process_profile({id}) = {result_value:?}");
        Ok(serde_json::from_value(result_value)?)
    }

    fn process_call(&self, id: &ProcessIdentifier, args: CapsuleMap) -> JuizResult<CapsulePtr> {
        let id_str: String = id.clone().into();
        self.send_update(
            &api::PROCESS_CALL,
            args,
            param(&[("identifier", id_str.as_str())]),
        )
    }

    fn process_call_partial(
        &self,
        id: &ProcessIdentifier,
        args: CapsuleMap,
    ) -> JuizResult<CapsulePtr> {
        let id_str: String = id.clone().into();
        self.send_update(
            &api::PROCESS_CALL_PARTIAL,
            args,
            param(&[("identifier", id_str.as_str())]),
        )
    }

    fn process_execute(&self, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        let id_str: String = id.clone().into();
        self.send_update(
            &api::PROCESS_EXECUTE,
            CapsuleMap::new(),
            param(&[("identifier", id_str.as_str())]),
        )
    }

    fn process_list(
        &self,
        recursive: bool,
        _caller_broker_profile: Option<Value>,
    ) -> JuizResult<Vec<ProcessIdentifier>> {
        log::trace!(
            "CRUDBrokerProxyAdapter({})::process_list(recursive={recursive})が呼ばれました。",
            self.name()
        );
        // 通ってきた System も送る (issue #559)
        let param: HashMap<String, String> = crate::brokers::walk::list_params(recursive)
            .into_iter()
            .collect();
        let v = self.send_read(&api::PROCESS_LIST, param)?.extract_value()?;
        log::debug!("【process_list()】得られたプロセスのリストは{v:}");
        let v_array = v.as_array().ok_or(JuizError::InvalidArgumentError { message: format!("Invalid argument for crud_broker_proxy.process_list. Return value is not array.") })?.clone();
        Ok(v_array
            .into_iter()
            .map(|v| serde_json::from_value(v))
            .collect::<serde_json::Result<Vec<ProcessIdentifier>>>()?)
    }

    fn process_push_by(
        &self,
        id: &ProcessIdentifier,
        arg_name: String,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("process_push_by({id}, {arg_name}, {value}");
        let mut cm: CapsuleMap = CapsuleMap::new();
        cm.insert("value".to_owned(), value);
        let cap = CapsulePtr::from(Into::<Value>::into(arg_name));
        cm.insert("arg_name".to_owned(), cap);

        self.send_update(
            &api::PROCESS_PUSH_BY,
            cm,
            param(&[("identifier", id.to_string().as_str())]),
        )
    }

    fn process_is_updated(&self, id: &ProcessIdentifier) -> JuizResult<bool> {
        self.send_read(
            &api::PROCESS_IS_UPDATED,
            param(&[("identifier", id.to_string().as_str())]),
        )?
        .lock_as_value(|v| v.as_bool())?
        .ok_or_else(|| {
            anyhow!(JuizError::InvalidValueError {
                message: "process/is_updated must return bool".to_owned()
            })
        })
    }

    fn process_pull(&self, id: &ProcessIdentifier) -> JuizResult<CapsulePtr> {
        self.send_update(
            &api::PROCESS_PULL,
            CapsuleMap::new(),
            param(&[("identifier", id.to_string().as_str())]),
        )
        .map(super::none_mark::decode)
    }

    fn process_try_connect_to(
        &mut self,
        connection_manifest: &ConnectionManifest,
    ) -> Result<ConnectionProfile, juiz_sdk::anyhow::Error> {
        log::trace!("process_try_connect_to({connection_manifest})が呼ばれました");
        let v: JuizResult<Value> = self
            .send_update(
                &api::PROCESS_TRY_CONNECT_TO,
                CapsuleMap::try_from(serde_json::to_value(connection_manifest)?)?,
                HashMap::from([]),
            )?
            .extract_value();
        log::debug!("process_try_connect_to({connection_manifest}) returns {v:?}");
        Ok(serde_json::from_value(v?)?)
    }

    fn process_notify_connected_from(
        &mut self,
        connection_manifest: &ConnectionManifest,
    ) -> Result<ConnectionProfile, juiz_sdk::anyhow::Error> {
        let v = self
            .send_update(
                &api::PROCESS_NOTIFY_CONNECTED_FROM,
                CapsuleMap::try_from(serde_json::to_value(connection_manifest)?)?,
                HashMap::from([]),
            )?
            .extract_value();
        Ok(serde_json::from_value(v?)?)
    }

    fn process_p_apply(
        &mut self,
        id: &ProcessIdentifier,
        arg_name: &str,
        value: CapsulePtr,
    ) -> JuizResult<CapsulePtr> {
        let mut map = CapsuleMap::new();
        map.insert("arg_name".to_owned(), jvalue!(arg_name).into());
        map.insert("value".to_owned(), value);
        self.send_update(
            &api::PROCESS_P_APPLY,
            map,
            param(&[("identifier", id.to_string().as_str())]),
        )
    }

    fn process_create(
        &mut self,
        manifest: &ProcessManifest,
    ) -> Result<ProcessProfile, juiz_sdk::anyhow::Error> {
        let v = capsule_value(self.send_create(
            &api::PROCESS_CREATE,
            jvalue!({"__manifest__": serde_json::to_value(manifest)?}),
            HashMap::new(),
        )?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn process_destroy(
        &mut self,
        identifier: &ProcessIdentifier,
    ) -> Result<ProcessProfile, juiz_sdk::anyhow::Error> {
        let v = capsule_value(self.send_delete(
            &api::PROCESS_DESTROY,
            param(&[("identifier", identifier.to_string().as_str())]),
        )?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn process_openapi_spec(&self, id: &ProcessIdentifier) -> JuizResult<Value> {
        log::trace!("【呼出】process_openapi_spec({id})");
        capsule_value(
            self.send_read(
                &api::PROCESS_OPENAPI_SPEC,
                param(&[("identifier", Into::<String>::into(id.clone()).as_str())]),
            )
            .and_then(|v| {
                log::trace!("【完了】process_openapi_spec({id})");
                Ok(v)
            })
            .or_else(|e| {
                log::error!("【エラー】process_openapi_spec({id})。エラーは ({e})");
                Err(e)
            })?,
        )
    }
}

impl SystemBrokerProxy for CRUDBrokerProxyAdapter {
    fn system_profile(&self) -> JuizResult<Value> {
        capsule_value(
            self.modify_profile(self.read_profile(&api::SYSTEM_PROFILE, HashMap::new())?)?,
        )
    }

    fn system_walk_via(&self, via: &[Uuid]) -> JuizResult<Value> {
        let mut param = HashMap::new();
        if !via.is_empty() {
            param.insert("via".to_owned(), crate::topics::via_to_param(via));
        }
        capsule_value(self.send_read(&api::SYSTEM_WALK, param)?)
    }

    fn system_profile_recursive_via(&self, via: &[Uuid]) -> JuizResult<Value> {
        let mut param = HashMap::from([("recursive".to_owned(), "true".to_owned())]);
        if !via.is_empty() {
            param.insert("via".to_owned(), crate::topics::via_to_param(via));
        }
        capsule_value(self.modify_profile(self.read_profile(&api::SYSTEM_PROFILE, param)?)?)
    }

    fn system_filesystem_list(&self, path_buf: std::path::PathBuf) -> JuizResult<Value> {
        // 以前は system/profile を読んでいた (issue #757)
        let path = path_buf.to_str().ok_or_else(|| {
            anyhow!(JuizError::InvalidArgumentError {
                message: format!("path is not valid UTF-8: {path_buf:?}"),
            })
        })?;
        capsule_value(self.send_read(&api::SYSTEM_FILESYSTEM_LIST, param(&[("path", path)]))?)
    }

    fn system_add_subsystem(&mut self, profile: Value) -> JuizResult<Value> {
        let mut cp = CapsuleMap::new();
        cp.insert("profile".to_owned(), profile.into());
        capsule_value(self.send_update(&api::SYSTEM_ADD_SUBSYSTEM, cp, HashMap::new())?)
    }

    fn system_uuid(&self) -> JuizResult<Value> {
        let v = self.send_read(&api::SYSTEM_UUID, HashMap::new())?;
        log::trace!("system_uuid() returns {v:?}");
        return v.lock_as_str(|obj| jvalue!(obj));
    }

    fn system_add_mastersystem(&mut self, profile: Value) -> JuizResult<Value> {
        log::trace!("CRUDBroker::system_add_mastersystem(profile='{profile:}') called");
        let mut cp = CapsuleMap::new();
        cp.insert("profile".to_owned(), profile.into());
        capsule_value(self.send_update(&api::SYSTEM_ADD_MASTERSYSTEM, cp, HashMap::new())?)
    }

    fn system_remove_subsystem(&mut self, uuid: Uuid) -> JuizResult<Value> {
        let mut cp = CapsuleMap::new();
        cp.insert("uuid".to_owned(), jvalue!(uuid.to_string()).into());
        capsule_value(self.send_update(&api::SYSTEM_REMOVE_SUBSYSTEM, cp, HashMap::new())?)
    }

    fn system_load_process(&mut self, language: String, filepath: String) -> JuizResult<Value> {
        let mut cp = CapsuleMap::new();
        cp.insert(
            "filepath".to_owned(),
            CapsulePtr::from(Value::from(filepath)),
        );
        cp.insert(
            "language".to_owned(),
            CapsulePtr::from(Value::from(language)),
        );
        capsule_value(self.send_update(&api::SYSTEM_LOAD_PROCESS, cp, HashMap::new())?)
    }

    fn system_load_container(&mut self, language: String, filepath: String) -> JuizResult<Value> {
        let mut cp = CapsuleMap::new();
        cp.insert(
            "filepath".to_owned(),
            CapsulePtr::from(Value::from(filepath)),
        );
        cp.insert(
            "language".to_owned(),
            CapsulePtr::from(Value::from(language)),
        );
        capsule_value(self.send_update(&api::SYSTEM_LOAD_CONTAINER, cp, HashMap::new())?)
    }

    fn system_load_container_process(
        &mut self,
        language: String,
        filepath: String,
    ) -> JuizResult<Value> {
        let mut cp = CapsuleMap::new();
        cp.insert(
            "filepath".to_owned(),
            CapsulePtr::from(Value::from(filepath)),
        );
        cp.insert(
            "language".to_owned(),
            CapsulePtr::from(Value::from(language)),
        );
        capsule_value(self.send_update(&api::SYSTEM_LOAD_CONTAINER_PROCESS, cp, HashMap::new())?)
    }

    fn system_load_component(
        &mut self,
        language: String,
        filepath: String,
    ) -> Result<juiz_sdk::manifests::ComponentManifest, juiz_sdk::anyhow::Error> {
        let mut cp = CapsuleMap::new();
        cp.insert(
            "filepath".to_owned(),
            CapsulePtr::from(Value::from(filepath)),
        );
        cp.insert(
            "language".to_owned(),
            CapsulePtr::from(Value::from(language)),
        );
        let v =
            capsule_value(self.send_update(&api::SYSTEM_LOAD_COMPONENT, cp, HashMap::new())?)?;
        Ok(serde_json::from_value(v)?)
    }
}

impl BrokerBrokerProxy for CRUDBrokerProxyAdapter {
    fn broker_list(
        &self,
        recursive: bool,
    ) -> Result<Vec<std::string::String>, juiz_sdk::anyhow::Error> {
        // 通ってきた System も送る (issue #559)
        let param: HashMap<String, String> = crate::brokers::walk::list_params(recursive)
            .into_iter()
            .collect();
        // 他のオブジェクトと同じく、core の識別子をこのブローカーを指す識別子に書き換える (issue #35)
        let v = capsule_value(self.send_read(&api::BROKER_LIST, param)?)?;
        Ok(serde_json::from_value(self._convert_identifier_names(&v)?)?)
    }

    fn broker_profile(&self, id: &Identifier) -> JuizResult<BrokerProfile> {
        capsule_value(self.modify_profile(
            self.read_profile(&api::BROKER_PROFILE, param(&[("identifier", id)]))?,
        )?)?
        .try_into()
    }
}

impl ExecutionContextBrokerProxy for CRUDBrokerProxyAdapter {
    fn ec_list(&self, recursive: bool) -> JuizResult<Vec<Identifier>> {
        log::trace!("CRUDBrokerProxyAdapter::ec_list() called");
        // 通ってきた System も送る (issue #559)
        let param: HashMap<String, String> = crate::brokers::walk::list_params(recursive)
            .into_iter()
            .collect();
        let vs = self.send_read(&api::EC_LIST, param)?.extract_value()?;
        vs.as_array()
            .ok_or(JuizError::InvalidArgumentError {
                message: format!("CRUDBrokerProxy.ec_list() error. result must be array."),
            })?
            .into_iter()
            .map(|v| Ok(serde_json::from_value(self.convert_identifier_name(v)?)?))
            .collect::<JuizResult<Vec<Identifier>>>()
    }

    fn ec_profile(&self, id: &Identifier) -> JuizResult<ExecutionContextProfile> {
        capsule_value(
            self.modify_profile(
                self.read_profile(&api::EC_PROFILE, param(&[("identifier", id)]))?,
            )?,
        )?
        .try_into()
    }

    fn ec_get_state(&self, id: &Identifier) -> JuizResult<ExecutionContextState> {
        Ok(serde_json::from_value(capsule_value(
            self.send_read(&api::EC_GET_STATE, param(&[("identifier", id)]))?,
        )?)?)
    }

    fn ec_start(&mut self, id: &Identifier) -> JuizResult<()> {
        self.send_update(&api::EC_START, CapsuleMap::new(), param(&[("identifier", id)]))?;
        Ok(())
    }

    fn ec_stop(&mut self, id: &Identifier) -> JuizResult<()> {
        self.send_update(&api::EC_STOP, CapsuleMap::new(), param(&[("identifier", id)]))?;
        Ok(())
    }

    fn ec_create(&mut self, manifest: &ExecutionContextManifest) -> JuizResult<ExecutionContextProfile> {
        capsule_value(self.send_create(
            &api::EC_CREATE,
            jvalue!({"__manifest__": Value::try_from(manifest)?}),
            HashMap::new(),
        )?)?
        .try_into()
    }

    fn ec_destroy(&mut self, identifier: &Identifier) -> JuizResult<ExecutionContextProfile> {
        capsule_value(self.send_delete(&api::EC_DESTROY, param(&[("identifier", identifier)]))?)?
            .try_into()
    }
}

impl TopicBrokerProxy for CRUDBrokerProxyAdapter {
    fn topic_list(&self) -> Result<Vec<TopicIdentifier>, juiz_sdk::anyhow::Error> {
        let mut param: HashMap<String, String> = HashMap::new();
        param.insert("recursive".to_owned(), true.to_string());
        let vs = capsule_value(self.send_read(&api::TOPIC_LIST, param)?)?;
        Ok(vs
            .as_array()
            .ok_or(JuizError::InvalidArgumentError {
                message: format!(
                    "CRudBrokerProxyHolder::topic_list() failed. Value must be array."
                ),
            })?
            .into_iter()
            .map(|v| serde_json::from_value(v.clone()))
            .collect::<serde_json::Result<Vec<TopicIdentifier>>>()?)
    }

    fn topic_push(
        &self,
        name: &str,
        capsule: CapsulePtr,
        pushed_system_uuid: Option<Uuid>,
    ) -> JuizResult<()> {
        log::trace!("topic_push({name}) called");
        let mut args = CapsuleMap::new();
        args.insert("input".to_owned(), capsule);
        let param_var = if let Some(system_uuid) = pushed_system_uuid {
            param(&[
                ("topic_name", name),
                ("system_uuid", system_uuid.to_string().as_str()),
            ])
        } else {
            param(&[("topic_name", name)])
        };
        self.send_update(&api::TOPIC_PUSH, args, param_var)
            .and_then(|_| Ok(()))
    }

    fn supports_shared_memory(&self) -> bool {
        self.broker.supports_shared_memory()
    }

    fn topic_push_shared(
        &self,
        name: &str,
        push: &crate::topics::shared_memory::SharedPush,
        pushed_system_uuid: Option<Uuid>,
    ) -> JuizResult<()> {
        log::trace!("topic_push_shared({name}) called");
        let param_var = if let Some(system_uuid) = pushed_system_uuid {
            param(&[
                ("topic_name", name),
                ("system_uuid", system_uuid.to_string().as_str()),
            ])
        } else {
            param(&[("topic_name", name)])
        };
        // 共有メモリの push も表の上は topic/push (update)
        check_request(&api::TOPIC_PUSH, CrudOp::Update, &param_var);
        self.broker.topic_push_shared(push, param_var)
    }

    fn topic_request_subscribe_via(
        &mut self,
        name: &str,
        opt_system_uuid: Option<Uuid>,
        via: &[Uuid],
    ) -> JuizResult<Value> {
        let mut param_var = if let Some(system_uuid) = opt_system_uuid {
            param(&[
                ("topic_name", name),
                ("system_uuid", system_uuid.to_string().as_str()),
            ])
        } else {
            param(&[("topic_name", name)])
        };
        if !via.is_empty() {
            param_var.insert("via".to_owned(), crate::topics::via_to_param(via));
        }
        self.send_update(&api::TOPIC_REQUEST_SUBSCRIBE, CapsuleMap::new(), param_var)
            .and_then(|cp| Ok(cp.lock_as_value(|v| v.clone())?))
    }

    fn topic_request_publish_via(
        &mut self,
        name: &str,
        opt_system_uuid: Option<Uuid>,
        via: &[Uuid],
    ) -> JuizResult<Value> {
        let mut param_var = if let Some(system_uuid) = opt_system_uuid {
            param(&[
                ("topic_name", name),
                ("system_uuid", system_uuid.to_string().as_str()),
            ])
        } else {
            param(&[("topic_name", name)])
        };
        if !via.is_empty() {
            param_var.insert("via".to_owned(), crate::topics::via_to_param(via));
        }
        self.send_update(&api::TOPIC_REQUEST_PUBLISH, CapsuleMap::new(), param_var)
            .and_then(|cp| Ok(cp.lock_as_value(|v| v.clone())?))
    }
}

impl ConnectionBrokerProxy for CRUDBrokerProxyAdapter {
    fn connection_list(&self, recursive: bool) -> JuizResult<Vec<ConnectionIdentifier>> {
        log::trace!("connection_list(recursive={recursive}) called");
        // 通ってきた System も送る (issue #559)
        let param: HashMap<String, String> = crate::brokers::walk::list_params(recursive)
            .into_iter()
            .collect();
        let value = self
            .send_read(&api::CONNECTION_LIST, param)?
            .extract_value()?;
        Ok(value
            .as_array()
            .ok_or(JuizError::InvalidArgumentError {
                message: format!(
                    "Invalid argument for CRUDBrokerRunner::connnection_list(). not array"
                ),
            })?
            .into_iter()
            .map(|v| ConnectionIdentifier::try_from(v.clone()))
            .collect::<JuizResult<Vec<ConnectionIdentifier>>>()?)
    }

    fn connection_profile(&self, id: &ConnectionIdentifier) -> JuizResult<ConnectionProfile> {
        Ok(serde_json::from_value(capsule_value(self.read_profile(
            &api::CONNECTION_PROFILE,
            param(&[("identifier", Into::<String>::into(id.clone()).as_str())]),
        )?)?)?)
    }

    fn connection_create(
        &mut self,
        manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        // このブローカーの先にあるプロセスは、サーバ側では core のプロセスとして探させる (issue #31)
        let mut manifest = manifest.clone();
        for id in [
            &mut manifest.source_process_id,
            &mut manifest.destination_process_id,
        ] {
            if id.broker_type_name == self.type_name() && id.broker_name == self.name() {
                id.broker_type_name = "core".to_owned();
                id.broker_name = "core".to_owned();
            }
        }
        Ok(serde_json::from_value(capsule_value(self.send_create(
            &api::CONNECTION_CREATE,
            jvalue!({"__manifest__": serde_json::to_value(manifest)?}),
            HashMap::new(),
        )?)?)?)
    }

    fn connection_destroy(&mut self, id: &ConnectionIdentifier) -> JuizResult<ConnectionProfile> {
        self.connection_destroy_from_system(id, None)
    }

    fn connection_destroy_from_system(
        &mut self,
        id: &ConnectionIdentifier,
        requester_system: Option<&str>,
    ) -> JuizResult<ConnectionProfile> {
        let identifier: String = id.clone().into();
        Ok(serde_json::from_value(capsule_value(self.send_delete(
            &api::CONNECTION_DESTROY,
            param(&system_pairs(&identifier, "requester_system", requester_system)),
        )?)?)?)
    }
}

impl CompositeBrokerProxy for CRUDBrokerProxyAdapter {
    fn composite_create(&mut self, manifest: &CompositeManifest) -> JuizResult<ProcessManifest> {
        let v = capsule_value(self.send_create(
            &api::COMPOSITE_CREATE,
            jvalue!({"__manifest__": serde_json::to_value(manifest)?}),
            HashMap::new(),
        )?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn composite_list(&self) -> JuizResult<Vec<String>> {
        let v = capsule_value(self.send_read(&api::COMPOSITE_LIST, HashMap::new())?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn composite_profile(&self, type_name: &str) -> JuizResult<ProcessManifest> {
        let v = capsule_value(
            self.read_profile(&api::COMPOSITE_PROFILE, param(&[("identifier", type_name)]))?,
        )?;
        Ok(serde_json::from_value(v)?)
    }

    fn composite_destroy(&mut self, type_name: &str) -> JuizResult<ProcessManifest> {
        let v = capsule_value(
            self.send_delete(&api::COMPOSITE_DESTROY, param(&[("identifier", type_name)]))?,
        )?;
        Ok(serde_json::from_value(v)?)
    }

    fn composite_container_create(&mut self, manifest: &Value) -> JuizResult<ContainerProfile> {
        let v = capsule_value(self.send_create(
            &api::COMPOSITE_CONTAINER_CREATE,
            jvalue!({"__manifest__": manifest}),
            HashMap::new(),
        )?)?;
        Ok(serde_json::from_value(v)?)
    }
}

impl TypeBrokerProxy for CRUDBrokerProxyAdapter {
    fn type_list(&self) -> JuizResult<Vec<crate::types::TypeEntry>> {
        let v = capsule_value(self.send_read(&api::TYPE_LIST, HashMap::new())?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn type_schema(&self, identifier: &str) -> JuizResult<juiz_sdk::types::TypeSchema> {
        let v = capsule_value(
            self.send_read(&api::TYPE_SCHEMA, param(&[("identifier", identifier)]))?,
        )?;
        Ok(serde_json::from_value(v)?)
    }
}

/// `identifier` と、あれば System の UUID (`source_system` など) の param (§19.2 の 7)
fn system_pairs<'a>(
    identifier: &'a str,
    key: &'a str,
    system: Option<&'a str>,
) -> Vec<(&'a str, &'a str)> {
    let mut pairs = vec![("identifier", identifier)];
    if let Some(s) = system {
        pairs.push((key, s));
    }
    pairs
}

/// Transformations の API (issue #370)
impl TransformationsBrokerProxy for CRUDBrokerProxyAdapter {
    fn container_pose_from_system(
        &self,
        identifier: &str,
        reference: &str,
        reference_system: Option<&str>,
    ) -> JuizResult<PoseStamped> {
        let mut pairs = vec![("identifier", identifier), ("reference", reference)];
        if let Some(s) = reference_system {
            pairs.push(("reference_system", s));
        }
        let v = capsule_value(self.send_read(&api::CONTAINER_POSE, param(&pairs))?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn container_pose_state(
        &self,
        query: &crate::transformations::api_types::PoseStateQuery,
    ) -> JuizResult<Value> {
        let pairs = query.to_params();
        let pairs = pairs
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect::<Vec<(&str, &str)>>();
        capsule_value(self.send_read(&api::CONTAINER_POSE_STATE, param(&pairs))?)
    }

    fn container_set_pose_from_system(
        &self,
        identifier: &str,
        reference: &str,
        reference_system: Option<&str>,
        pose: &Pose,
    ) -> JuizResult<PoseStamped> {
        let mut args = CapsuleMap::new();
        args.insert("reference".to_owned(), jvalue!(reference).into());
        args.insert("pose".to_owned(), serde_json::to_value(pose)?.into());
        let mut pairs = vec![("identifier", identifier)];
        if let Some(s) = reference_system {
            pairs.push(("reference_system", s));
        }
        let v = capsule_value(self.send_update(&api::CONTAINER_SET_POSE, args, param(&pairs))?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn transform_list(&self) -> JuizResult<Vec<String>> {
        let v = capsule_value(self.send_read(&api::TRANSFORM_LIST, HashMap::new())?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn transform_profile_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
    ) -> JuizResult<TransformProfile> {
        capsule_value(self.read_profile(
            &api::TRANSFORM_PROFILE,
            param(&system_pairs(identifier, "source_system", source_system)),
        )?)?
        .try_into()
    }

    fn transform_create(&self, manifest: &TransformManifest) -> JuizResult<TransformProfile> {
        capsule_value(self.send_create(
            &api::TRANSFORM_CREATE,
            jvalue!({"__manifest__": serde_json::to_value(manifest)?}),
            HashMap::new(),
        )?)?
        .try_into()
    }

    fn transform_update_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
        translation: Option<Vector3>,
        rotation: Option<Quaternion>,
    ) -> JuizResult<TransformProfile> {
        let mut args = CapsuleMap::new();
        if let Some(t) = translation {
            args.insert("translation".to_owned(), serde_json::to_value(t)?.into());
        }
        if let Some(r) = rotation {
            args.insert("rotation".to_owned(), serde_json::to_value(r)?.into());
        }
        capsule_value(self.send_update(
            &api::TRANSFORM_UPDATE,
            args,
            param(&system_pairs(identifier, "source_system", source_system)),
        )?)?
        .try_into()
    }

    fn transform_destroy_from_system(
        &self,
        identifier: &str,
        source_system: Option<&str>,
    ) -> JuizResult<TransformProfile> {
        capsule_value(self.send_delete(
            &api::TRANSFORM_DESTROY,
            param(&system_pairs(identifier, "source_system", source_system)),
        )?)?
        .try_into()
    }

    fn anchor_list(&self) -> JuizResult<Vec<String>> {
        let v = capsule_value(self.send_read(&api::ANCHOR_LIST, HashMap::new())?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn anchor_update(&self, identifier: &str) -> JuizResult<AnchorUpdated> {
        capsule_value(self.send_update(
            &api::ANCHOR_UPDATE,
            CapsuleMap::new(),
            param(&[("identifier", identifier)]),
        )?)?
        .try_into()
    }

    fn transformations_tree(&self, anchor: &str) -> JuizResult<TransformTreeNode> {
        capsule_value(self.send_read(&api::TRANSFORMATIONS_TREE, param(&[("anchor", anchor)]))?)?
        .try_into()
    }

    fn pose_listener_list(&self) -> JuizResult<Vec<String>> {
        let v = capsule_value(self.send_read(&api::POSE_LISTENER_LIST, HashMap::new())?)?;
        Ok(serde_json::from_value(v)?)
    }

    fn pose_listener_profile(&self, identifier: &str) -> JuizResult<PoseListenerProfile> {
        capsule_value(self.read_profile(
            &api::POSE_LISTENER_PROFILE,
            param(&[("identifier", identifier)]),
        )?)?
        .try_into()
    }

    fn pose_listener_create(&mut self, manifest: &PoseListenerManifest) -> JuizResult<PoseListenerProfile> {
        capsule_value(self.send_create(
            &api::POSE_LISTENER_CREATE,
            jvalue!({"__manifest__": serde_json::to_value(manifest)?}),
            HashMap::new(),
        )?)?
        .try_into()
    }

    fn pose_listener_destroy(&self, identifier: &str) -> JuizResult<PoseListenerProfile> {
        capsule_value(self.send_delete(
            &api::POSE_LISTENER_DESTROY,
            param(&[("identifier", identifier)]),
        )?)?
        .try_into()
    }
}

impl BrokerProxy for CRUDBrokerProxyAdapter {
    fn is_in_charge_for_process(&self, id: &Identifier) -> JuizResult<bool> {
        // メッセンジャー系の BrokerProxy が持っていたものを、表の行で送る (issue #748)
        let v = capsule_value(self.send_read(
            &api::PROCESS_IS_IN_CHARGE,
            param(&[("identifier", id.as_str())]),
        )?)?;
        v.as_bool().ok_or_else(|| {
            anyhow!(JuizError::InvalidArgumentError {
                message: format!("process/is_in_charge returned non-boolean value ({v})"),
            })
        })
    }
}
