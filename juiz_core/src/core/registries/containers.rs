//! Container 群の登録所 (issue #749)。Container の Factory と、作った Container (組み込みの Anchor・Frame・
//! CompositeContainer を含む) を持つ

use std::collections::BTreeMap;
use std::ops::Deref;

use juiz_sdk::anyhow::{anyhow, Context};
use juiz_sdk::manifests::{
    AnchorManifest, ContainerIdentifier, ContainerProfile, COMPOSITE_CONTAINER_TYPE_NAME,
};
use juiz_sdk::utils::manifest_util::construct_id;

use crate::containers::{composite_container_new, CompositeContainer};
use crate::core::core_store::ObjectCollection;
use crate::prelude::*;

pub struct ContainerRegistry {
    inner: Box<ObjectCollection<ContainerPtr, ContainerFactoryPtr>>,
}

/// 一覧・Factory・ID での取り出しなど、読むだけの操作はそのまま使う
impl Deref for ContainerRegistry {
    type Target = ObjectCollection<ContainerPtr, ContainerFactoryPtr>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl ContainerRegistry {
    pub fn new() -> Self {
        ContainerRegistry {
            inner: ObjectCollection::new("container"),
        }
    }

    pub fn clear(&mut self) -> JuizResult<()> {
        self.inner.clear()
    }

    pub fn register_factory(&mut self, type_name: &str, f: ContainerFactoryPtr) -> JuizResult<()> {
        self.inner.register_factory(type_name, f)
    }

    pub fn register(&mut self, id: &Identifier, c: ContainerPtr) -> JuizResult<&ContainerPtr> {
        self.inner.register(id, c)
    }

    pub fn deregister_by_id(&mut self, id: &Identifier) -> JuizResult<ContainerPtr> {
        self.inner.deregister_by_id(id)
    }

    /// Factory で作る前の準備。Factory を探し、Factory の引数の既定値を `args` に補い、
    /// 作られる Container の ID を検査して二重登録を断る (issue #148)
    pub fn prepare_create(
        &self,
        type_name: &str,
        name: &str,
        mut args: CapsuleMap,
    ) -> JuizResult<(ContainerFactoryPtr, CapsuleMap)> {
        let f = self
            .inner
            .factory(type_name)
            .with_context(|| format!("searching container factory '{type_name}'"))
            .or_else(|e| {
                log::error!("container_factory({}) not found", type_name);
                Err(e)
            })?
            .clone();
        let factory_profile = f.lock()?.profile_full()?;
        let arguments = obj_get(&factory_profile, "container_factory")
            .and_then(|m| obj_get_array(m, "arguments"))
            .map(|a| a.clone())
            .unwrap_or_default();
        for arg in arguments.iter() {
            let (Ok(arg_name), Ok(default_value)) =
                (obj_get_str(arg, "name"), obj_get(arg, "default"))
            else {
                continue;
            };
            if args.get(arg_name).is_err() {
                let mut cp = CapsulePtr::new();
                cp.replace_with_value(default_value.clone());
                args.insert(arg_name.to_owned(), cp);
            }
        }
        let id = container_identifier_from_args(type_name, name, &args)?;
        id.validate()?;
        self.inner.check_not_registered(&id.to_string())?;
        Ok((f, args))
    }

    /// Frame (座標系だけの組み込みの Container、type_name `frame`) を作って登録する
    /// (docs/spec/container-model.md §13.1)。ContainerProcess は付けられない
    pub fn create_frame(&mut self, name: &str, args: &CapsuleMap) -> JuizResult<ContainerPtr> {
        let type_name = juiz_sdk::manifests::FRAME_TYPE_NAME;
        let id = container_identifier_from_args(type_name, name, args)?;
        id.validate()?;
        self.inner.check_not_registered(&id.to_string())?;
        reject_processes(args, "Frame", type_name)?;
        let c = crate::transformations::frame_container_new(&id.name, &id.namespace)?;
        log::info!("【作成】Frame({})", id);
        Ok(self.inner.register(&id.to_string(), c)?.clone())
    }

    /// Anchor (`periodic_anchor` / `static_anchor`) を作って登録する (docs/spec/transformations.md §4)
    pub fn create_anchor(
        &mut self,
        type_name: &str,
        name: &str,
        args: &CapsuleMap,
    ) -> JuizResult<(ContainerPtr, AnchorManifest)> {
        let id = container_identifier_from_args(type_name, name, args)?;
        id.validate()?;
        self.inner.check_not_registered(&id.to_string())?;
        let mut manifest = ContainerManifest::new(type_name)
            .name(id.name.as_str())
            .namespace(id.namespace.as_str());
        if let Ok(rate) = args.get("rate") {
            manifest.rate = Some(rate.lock_as_value(|v| {
                v.as_f64().ok_or_else(|| {
                    anyhow!(JuizError::ContainerManifestInvalidError {
                        message: format!("rate of {type_name} must be a number, but {v}"),
                    })
                })
            })??);
        }
        reject_processes(args, "Anchor", type_name)?;
        let anchor = AnchorManifest::from_container_manifest(&manifest)?.ok_or_else(|| {
            anyhow!(JuizError::InvalidValueError {
                message: format!("'{type_name}' is not an anchor type"),
            })
        })?;
        let c = crate::transformations::anchor_container_new(&id.name, &id.namespace, anchor)?;
        log::info!("【作成】Anchor({})", id);
        Ok((self.inner.register(&id.to_string(), c)?.clone(), anchor))
    }

    /// CompositeContainer を作って登録する (issue #168、仕様 §7.1)
    ///
    /// `slots` はスロット名 → 参照先の Container。値は ID 文字列 (`://` を含む) か名前で、
    /// 名前は `namespace` (CompositeContainer のネームスペース) から解決する (先頭 `/` は絶対)。
    /// 参照先はこの juiz プロセスの Container でなければならない。
    pub fn create_composite(
        &mut self,
        name: &str,
        namespace: &str,
        slots: &BTreeMap<String, String>,
    ) -> JuizResult<ContainerPtr> {
        let id = ContainerManifest::new(COMPOSITE_CONTAINER_TYPE_NAME)
            .name(name)
            .namespace(namespace)
            .identifier()?;
        id.validate()?;
        self.inner.check_not_registered(&id.to_string())?;
        let mut resolved = BTreeMap::new();
        for (slot, reference) in slots.iter() {
            let c = self
                .resolve_slot_container(namespace, reference)
                .with_context(|| {
                    format!("resolving slot '{slot}' of CompositeContainer({name})")
                })?;
            resolved.insert(slot.clone(), c);
        }
        let c = composite_container_new(name, namespace, resolved)?;
        log::info!("【作成】CompositeContainer({})", id);
        Ok(self.inner.register(&id.to_string(), c)?.clone())
    }

    /// スロットの参照先の Container を探す。ID 文字列か、`namespace` から解決する名前
    fn resolve_slot_container(&self, namespace: &str, reference: &str) -> JuizResult<ContainerPtr> {
        let not_found = || {
            anyhow!(JuizError::ObjectCanNotFoundByIdError {
                id: reference.to_owned(),
            })
        };
        let container = if reference.contains("://") {
            let id = ContainerIdentifier::try_from(reference.to_owned())?;
            if id.broker_type_name != "core" {
                return Err(anyhow!(JuizError::InvalidValueError {
                    message: format!(
                        "slot container must be in this juiz process, but '{reference}'"
                    ),
                }));
            }
            self.inner
                .get(&id.to_string())
                .map_err(|_| not_found())?
                .clone()
        } else {
            let full = juiz_sdk::topic_identifier::resolve_topic_name(namespace, reference)?;
            let (ns, n) = full.rsplit_once('/').unwrap_or(("", full.as_str()));
            let found = self
                .inner
                .objects()
                .values()
                .filter(|c| {
                    let cid = c.identifier();
                    cid.name == n && cid.namespace == ns
                })
                .cloned()
                .collect::<Vec<ContainerPtr>>();
            match found.len() {
                0 => return Err(not_found()),
                1 => found[0].clone(),
                _ => {
                    return Err(anyhow!(JuizError::InvalidValueError {
                        message: format!(
                            "slot container name '{reference}' is ambiguous. Use the identifier instead."
                        ),
                    }))
                }
            }
        };
        if container.identifier().type_name == COMPOSITE_CONTAINER_TYPE_NAME {
            return Err(anyhow!(JuizError::InvalidValueError {
                message: format!(
                    "slot container must not be a {COMPOSITE_CONTAINER_TYPE_NAME} ('{reference}')"
                ),
            }));
        }
        Ok(container)
    }

    /// `id` の Container をスロットで参照している CompositeContainer の ID (名前の順)
    pub fn composites_referring_to(&self, id: &ContainerIdentifier) -> JuizResult<Vec<String>> {
        let mut ids = Vec::new();
        for c in self.inner.objects().values() {
            if c.identifier().type_name != COMPOSITE_CONTAINER_TYPE_NAME {
                continue;
            }
            let guard = c.lock()?;
            if let Some(cc) = guard.downcast_ref::<CompositeContainer>() {
                if cc.refers_to(id) {
                    ids.push(c.identifier().into());
                }
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// その ID の ContainerProcess を持っている Container
    pub fn owner_of_process(&self, process_id: &str) -> Option<ContainerPtr> {
        let process_id = process_id.to_owned();
        self.inner
            .objects()
            .values()
            .find(|c| {
                c.lock()
                    .map(|c| c.process(&process_id).is_some())
                    .unwrap_or(false)
            })
            .cloned()
    }

    /// 登録を外して Factory で捨てる。ContainerProcess・Transformations・3D モデルの後始末は呼び出し側が先にする。
    /// CompositeContainer と組み込みの Container は Factory を持たないので、profile を返すだけ
    /// (CompositeContainer は消すとスロットの参照を放す。参照先は消さない)
    pub fn destroy(&mut self, container: ContainerPtr) -> JuizResult<ContainerProfile> {
        let id = container.identifier();
        self.inner.deregister_by_id(&id.to_string())?;
        if id.type_name == COMPOSITE_CONTAINER_TYPE_NAME
            || juiz_sdk::manifests::is_builtin_container_type_name(&id.type_name)
        {
            let profile = container.lock()?.profile()?;
            return Ok(profile);
        }
        let f = self.inner.factory(id.type_name.as_str())?;
        f.lock_mut()?.destroy_container(container)
    }

    /// この System の Container を型名と名前で探す
    pub fn get_by_type_and_name(&self, type_name: &str, name: &str) -> JuizResult<ContainerPtr> {
        Ok(self
            .inner
            .get(&construct_id("Container", type_name, name, "core", "core"))?
            .clone())
    }

    pub fn ids(&self) -> Vec<ContainerIdentifier> {
        self.inner
            .objects()
            .values()
            .map(|c| c.identifier())
            .collect()
    }

    pub fn factories_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.inner
            .factories()
            .values()
            .map(|f| f.lock().and_then(|f| f.profile_full()))
            .collect()
    }
}

/// 組み込みの Container (Anchor・Frame) は ContainerProcess を持てない
fn reject_processes(args: &CapsuleMap, what: &str, type_name: &str) -> JuizResult<()> {
    if let Ok(processes) = args.get("processes") {
        let has_processes = processes
            .lock_as_value(|v| v.as_array().is_some_and(|a| !a.is_empty()))
            .unwrap_or(false);
        if has_processes {
            return Err(anyhow!(JuizError::ContainerManifestInvalidError {
                message: format!("{what} ({type_name}) can not have processes."),
            }));
        }
    }
    Ok(())
}

/// Container を作る前に、作られる Container の ID を引数から求める。
///
/// ContainerFactoryImpl::create_container と同じく、引数の `name` があればそれを、無ければ `name` を使う。
fn container_identifier_from_args(
    type_name: &str,
    name: &str,
    args: &CapsuleMap,
) -> JuizResult<ContainerIdentifier> {
    let string_arg = |key: &str| -> JuizResult<Option<String>> {
        match args.get(key) {
            Err(_) => Ok(None),
            Ok(cap) => cap.lock_as_value(|v| v.as_str().map(|s| s.to_owned())),
        }
    };
    let name = string_arg("name")?.unwrap_or_else(|| name.to_owned());
    let namespace = string_arg("namespace")?.unwrap_or_default();
    ContainerManifest::new(type_name)
        .name(name.as_str())
        .namespace(namespace.as_str())
        .identifier()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::registries::testing::*;

    #[test]
    fn frame_is_created_once() {
        let mut r = ContainerRegistry::new();
        let c = r.create_frame("f0", &CapsuleMap::new()).unwrap();
        assert_eq!(
            c.identifier().type_name,
            juiz_sdk::manifests::FRAME_TYPE_NAME
        );
        assert!(r
            .get_by_type_and_name(juiz_sdk::manifests::FRAME_TYPE_NAME, "f0")
            .is_ok());
        assert!(r.create_frame("f0", &CapsuleMap::new()).is_err());
        assert_eq!(r.ids().len(), 1);
    }

    #[test]
    fn name_and_namespace_in_args_are_used() {
        let mut r = ContainerRegistry::new();
        let args: CapsuleMap =
            vec![("name", jvalue!("f1")), ("namespace", jvalue!("robot"))].into();
        let c = r.create_frame("ignored", &args).unwrap();
        assert_eq!(c.identifier().name, "f1");
        assert_eq!(c.identifier().namespace, "robot");
    }

    #[test]
    fn builtin_containers_can_not_have_processes() {
        let mut r = ContainerRegistry::new();
        let args: CapsuleMap = vec![("processes", jvalue!([{"type_name": "x"}]))].into();
        assert!(r.create_frame("f0", &args).is_err());
        assert!(r.create_anchor("static_anchor", "a0", &args).is_err());
        assert!(r.ids().is_empty());
    }

    #[test]
    fn anchor_rate_must_be_number() {
        let mut r = ContainerRegistry::new();
        let args: CapsuleMap = vec![("rate", jvalue!("fast"))].into();
        assert!(r.create_anchor("periodic_anchor", "a0", &args).is_err());
        let (c, anchor) = r
            .create_anchor("static_anchor", "a1", &CapsuleMap::new())
            .unwrap();
        assert_eq!(c.identifier().name, "a1");
        assert!(matches!(
            anchor.kind,
            juiz_sdk::manifests::AnchorKind::Static
        ));
        let profile = r.destroy(c).unwrap();
        assert_eq!(profile.manifest.name.as_deref(), Some("a1"));
        assert!(r.ids().is_empty());
    }

    #[test]
    fn composite_container_refers_slots_and_blocks_nothing_itself() {
        let mut r = frame_registry(&["base", "camera"]);
        let slots = BTreeMap::from([
            ("a".to_owned(), "base".to_owned()),
            ("b".to_owned(), "camera".to_owned()),
        ]);
        let cc = r.create_composite("cc0", "", &slots).unwrap();
        let base = r
            .get_by_type_and_name(juiz_sdk::manifests::FRAME_TYPE_NAME, "base")
            .unwrap();
        assert_eq!(
            r.composites_referring_to(&base.identifier()).unwrap(),
            vec![Into::<String>::into(cc.identifier())]
        );
        // スロットの参照先が無い・CompositeContainer を指すのはエラー
        let missing = BTreeMap::from([("a".to_owned(), "nothing".to_owned())]);
        assert!(r.create_composite("cc1", "", &missing).is_err());
        let nested = BTreeMap::from([("a".to_owned(), "cc0".to_owned())]);
        assert!(r.create_composite("cc2", "", &nested).is_err());
        r.destroy(cc).unwrap();
        assert!(r
            .composites_referring_to(&base.identifier())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn prepare_create_needs_factory() {
        let r = ContainerRegistry::new();
        assert!(r
            .prepare_create("nothing", "n0", CapsuleMap::new())
            .is_err());
    }
}
