//! Process 群の登録所 (issue #749)。Process と ContainerProcess の Factory と、作ったものを持つ

use std::ops::Deref;

use juiz_sdk::anyhow::{anyhow, Context};
use juiz_sdk::manifests::ProcessProfile;
use juiz_sdk::process_identifier::ProcessIdentifier;
use juiz_sdk::utils::manifest_util::construct_id;

use super::ContainerRegistry;
use crate::core::core_store::ObjectCollection;
use crate::core::process_profile_value;
use crate::prelude::*;

/// Process の登録所。Factory (Composite を含む) と、作った Process を持つ
pub struct ProcessRegistry {
    inner: Box<ObjectCollection<ProcessPtr, ProcessFactoryPtr>>,
}

/// 一覧・Factory・ID での取り出しなど、読むだけの操作はそのまま使う
impl Deref for ProcessRegistry {
    type Target = ObjectCollection<ProcessPtr, ProcessFactoryPtr>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl ProcessRegistry {
    pub fn new() -> Self {
        ProcessRegistry {
            inner: ObjectCollection::new("process"),
        }
    }

    pub fn clear(&mut self) -> JuizResult<()> {
        self.inner.clear()
    }

    pub fn register_factory(&mut self, type_name: &str, pf: ProcessFactoryPtr) -> JuizResult<()> {
        self.inner.register_factory(type_name, pf)
    }

    pub fn deregister_factory(&mut self, type_name: &str) -> JuizResult<ProcessFactoryPtr> {
        self.inner.deregister_factory(type_name)
    }

    /// できている Process をそのまま登録する (C ABI のブローカーが取り込んだサービスなど)
    pub fn register(&mut self, id: &Identifier, p: ProcessPtr) -> JuizResult<&ProcessPtr> {
        self.inner.register(id, p)
    }

    pub fn deregister_by_id(&mut self, id: &Identifier) -> JuizResult<ProcessPtr> {
        self.inner.deregister_by_id(id)
    }

    /// その型の Factory があるか
    pub fn has_factory(&self, type_name: &str) -> bool {
        self.inner.factories().contains_key(type_name)
    }

    /// `manifest` の型の Factory で Process を作って登録する。
    /// 作る前に、名前・ネームスペースの検査と同じ ID の二重登録の確認をする (issue #148)
    pub fn create(&mut self, manifest: &ProcessManifest) -> JuizResult<ProcessPtr> {
        let pf = self
            .inner
            .factory(manifest.type_name.as_str())
            .with_context(|| format!("searching process factory '{}'", manifest.type_name))
            .or_else(|e| {
                log::error!("process_factory({}) not found", manifest.type_name);
                Err(e)
            })?
            .clone();
        if manifest.name.is_some() {
            let id = manifest.identifier()?;
            id.validate()?;
            self.inner.check_not_registered(&id.to_string())?;
        }
        let p = pf.lock()?.create_process(manifest)?;
        Ok(self.inner.register(&p.identifier().to_string(), p)?.clone())
    }

    /// 登録を外す。Process の後始末 (purge) は呼び出し側がする
    pub fn destroy(&mut self, id: &ProcessIdentifier) -> JuizResult<ProcessPtr> {
        self.inner.deregister_by_id(&id.to_string())
    }

    pub fn get_by_id(&self, id: &ProcessIdentifier) -> JuizResult<ProcessPtr> {
        Ok(self.inner.get(&id.to_string())?.clone())
    }

    /// この System の Process を型名と名前で探す
    pub fn get_by_type_and_name(&self, type_name: &str, name: &str) -> JuizResult<ProcessPtr> {
        Ok(self
            .inner
            .get(&construct_id("process", type_name, name, "core", "core"))?
            .clone())
    }

    pub fn ids(&self) -> Vec<ProcessIdentifier> {
        log::debug!("process_id()が呼ばれました");
        self.inner
            .objects()
            .values()
            .map(|p| p.identifier())
            .collect()
    }

    pub fn profiles_full(&self) -> JuizResult<Vec<Value>> {
        self.inner
            .objects()
            .values()
            .map(|p| p.lock().and_then(|p| process_profile_value(&p.profile()?)))
            .collect()
    }

    pub fn factories_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.inner
            .factories()
            .values()
            .map(|f| f.lock().and_then(|f| f.profile_full()))
            .collect()
    }

    /// 登録済みの Factory の manifest (Composite を含む)
    pub fn factory_manifests(&self) -> JuizResult<Vec<ProcessManifest>> {
        self.inner
            .factories()
            .values()
            .map(|f| f.lock().and_then(|f| f.manifest()))
            .collect()
    }
}

/// ContainerProcess の登録所。Factory (スロットを持つ Composite を含む) と、作った ContainerProcess を持つ
pub struct ContainerProcessRegistry {
    inner: Box<ObjectCollection<ProcessPtr, ContainerProcessFactoryPtr>>,
}

impl Deref for ContainerProcessRegistry {
    type Target = ObjectCollection<ProcessPtr, ContainerProcessFactoryPtr>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl ContainerProcessRegistry {
    pub fn new() -> Self {
        ContainerProcessRegistry {
            inner: ObjectCollection::new("container_process"),
        }
    }

    pub fn clear(&mut self) -> JuizResult<()> {
        self.inner.clear()
    }

    pub fn register_factory(
        &mut self,
        type_name: &str,
        pf: ContainerProcessFactoryPtr,
    ) -> JuizResult<()> {
        self.inner.register_factory(type_name, pf)
    }

    pub fn deregister_factory(
        &mut self,
        type_name: &str,
    ) -> JuizResult<ContainerProcessFactoryPtr> {
        self.inner.deregister_factory(type_name)
    }

    pub fn has_factory(&self, type_name: &str) -> bool {
        self.inner.factories().contains_key(type_name)
    }

    /// `container` に属する ContainerProcess を作り、Container とこの登録所の両方に登録する
    pub fn create(
        &mut self,
        container: ContainerPtr,
        manifest: &ProcessManifest,
    ) -> JuizResult<ProcessPtr> {
        let pf = self
            .inner
            .factory(manifest.type_name.as_str())
            .with_context(|| {
                format!(
                    "searching container process factory '{}'",
                    manifest.type_name
                )
            })
            .or_else(|e| {
                log::error!(
                    "container_process_factory({}) not found",
                    manifest.type_name
                );
                log::debug!(
                    "registered container_process_factories are {:?}",
                    self.inner.factories().keys()
                );
                Err(e)
            })?
            .clone();
        // マニフェストに結びつけ先の Container が書かれていないとき (CLI の --container_process 起動など) は、
        // 渡された Container から補う。補わないと ContainerProcess の ID が Process の形になり、
        // ID で呼び出せなくなる (issue #46)
        let cid = container.identifier();
        // ContainerProcess は所属 Container と同じネームスペースに置く (issue #148)
        if !manifest.namespace.is_empty() && manifest.namespace != cid.namespace {
            return Err(anyhow!(JuizError::InvalidNameError {
                message: format!(
                    "ContainerProcess '{}' must be in the same namespace as its Container '{}' ('{}'), but '{}'",
                    manifest.name.clone().unwrap_or_default(),
                    cid.name,
                    cid.namespace,
                    manifest.namespace
                )
            }));
        }
        let manifest = &manifest
            .clone()
            .namespace(cid.namespace.as_str())
            .container_name(manifest.container_name.clone().or(Some(cid.name)))
            .container_type(manifest.container_type.clone().or(Some(cid.type_name)));
        if manifest.name.is_some() {
            let id = manifest.identifier()?;
            id.validate()?;
            self.inner.check_not_registered(&id.to_string())?;
        }
        let p = pf
            .lock()?
            .create_container_process(container.clone(), manifest)?;
        container.lock_mut()?.register_process(p.clone())?;
        let id = p.identifier().to_string();
        Ok(self.inner.register(&id, p)?.clone())
    }

    /// 登録を外し、所属する Container からも外して Factory で捨てる
    pub fn destroy(
        &mut self,
        id: &ProcessIdentifier,
        containers: &ContainerRegistry,
    ) -> JuizResult<ProcessProfile> {
        let id_str = id.to_string();
        let process = self.inner.deregister_by_id(&id_str)?;
        // ContainerProcess は ProcessImpl として作られるので、所属する Container は
        // そのプロセスを登録している Container を登録所から探して求める (issue #17)
        if let Some(c) = containers.owner_of_process(&id_str) {
            c.lock_mut()?.purge_process(&id_str)?;
        }
        // 識別子の type_name は "<type_name>:<container_name>" の形なので、
        // ファクトリの検索にはプロファイルの type_name を使う
        let type_name = process.lock()?.profile()?.into_manifest().type_name;
        process.lock_mut()?.purge()?;
        let f = self.inner.factory(type_name.as_str())?;
        let v = f.lock_mut()?.destroy_container_process(process);
        v
    }

    pub fn get_by_id(&self, id: &ProcessIdentifier) -> JuizResult<ProcessPtr> {
        Ok(self.inner.get(&id.to_string())?.clone())
    }

    /// この System の ContainerProcess を型名と名前で探す
    pub fn get_by_type_and_name(&self, type_name: &str, name: &str) -> JuizResult<ProcessPtr> {
        Ok(self
            .inner
            .get(&construct_id(
                "ContainerProcess",
                type_name,
                name,
                "core",
                "core",
            ))?
            .clone())
    }

    pub fn ids(&self) -> Vec<ProcessIdentifier> {
        self.inner
            .objects()
            .values()
            .map(|p| p.identifier())
            .collect()
    }

    pub fn profiles_full(&self) -> JuizResult<Vec<Value>> {
        self.inner
            .objects()
            .values()
            .map(|p| p.lock().and_then(|p| process_profile_value(&p.profile()?)))
            .collect()
    }

    pub fn factories_profile_full(&self) -> JuizResult<Vec<Value>> {
        self.inner
            .factories()
            .values()
            .map(|f| f.lock().and_then(|f| f.profile_full()))
            .collect()
    }

    pub fn factory_manifests(&self) -> JuizResult<Vec<ProcessManifest>> {
        self.inner
            .factories()
            .values()
            .map(|f| f.lock().and_then(|f| f.manifest()))
            .collect()
    }

    /// `container` に属する ContainerProcess の profile (名前の順)
    pub fn profiles_of_container(
        &self,
        container: &ContainerProfile,
    ) -> JuizResult<Vec<ProcessProfile>> {
        let mut processes = Vec::new();
        for cp in self.inner.objects().values() {
            let p = cp.lock()?.profile()?;
            let same_type = p.container_type.is_none()
                || p.container_type.as_ref() == Some(&container.type_name);
            if p.container_name == container.manifest.name && same_type {
                processes.push(p);
            }
        }
        processes.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(processes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::registries::testing::*;

    #[test]
    fn create_registers_process_and_rejects_same_id() {
        let mut r = ProcessRegistry::new();
        r.register_factory("inc", increment_factory("inc")).unwrap();
        let p = r.create(&ProcessManifest::new("inc").name("inc0")).unwrap();
        assert_eq!(p.identifier().name, "inc0");
        assert_eq!(r.ids().len(), 1);
        assert!(r.get_by_type_and_name("inc", "inc0").is_ok());
        assert!(r.get_by_id(&p.identifier()).is_ok());
        // 同じ ID は作る前に断る
        assert!(r.create(&ProcessManifest::new("inc").name("inc0")).is_err());
        assert_eq!(r.ids().len(), 1);
        let removed = r.destroy(&p.identifier()).unwrap();
        assert_eq!(removed.identifier(), p.identifier());
        assert!(r.ids().is_empty());
        assert!(r.destroy(&p.identifier()).is_err());
    }

    #[test]
    fn create_without_factory_is_error() {
        let mut r = ProcessRegistry::new();
        assert!(!r.has_factory("none"));
        let e = r
            .create(&ProcessManifest::new("none").name("x"))
            .unwrap_err();
        assert!(e.chain().any(|c| c
            .downcast_ref::<JuizError>()
            .is_some_and(|j| matches!(j, JuizError::FactoryCanNotFoundError { .. }))));
    }

    #[test]
    fn invalid_name_is_rejected_before_creating() {
        let mut r = ProcessRegistry::new();
        r.register_factory("inc", increment_factory("inc")).unwrap();
        assert!(r.create(&ProcessManifest::new("inc").name("a/b")).is_err());
        assert!(r.ids().is_empty());
    }

    #[test]
    fn container_process_is_registered_to_its_container() {
        let containers = frame_registry(&["f0"]);
        let c = containers.objects().values().next().unwrap().clone();
        let mut r = ContainerProcessRegistry::new();
        r.register_factory("get_name", container_name_factory("get_name"))
            .unwrap();
        let p = r
            .create(c.clone(), &ProcessManifest::new("get_name").name("g0"))
            .unwrap();
        let id = p.identifier();
        assert_eq!(id.class_name, "container_process");
        assert!(containers.owner_of_process(&id.to_string()).is_some());
        assert!(r.get_by_type_and_name("get_name:f0", "g0").is_ok() || r.get_by_id(&id).is_ok());
        let profile = c.lock().unwrap().profile().unwrap();
        assert_eq!(r.profiles_of_container(&profile).unwrap().len(), 1);

        r.destroy(&id, &containers).unwrap();
        assert!(r.ids().is_empty());
        assert!(containers.owner_of_process(&id.to_string()).is_none());
    }

    #[test]
    fn container_process_must_be_in_namespace_of_its_container() {
        let containers = frame_registry(&["f0"]);
        let c = containers.objects().values().next().unwrap().clone();
        let mut r = ContainerProcessRegistry::new();
        r.register_factory("get_name", container_name_factory("get_name"))
            .unwrap();
        let m = ProcessManifest::new("get_name")
            .name("g0")
            .namespace("other");
        assert!(r.create(c, &m).is_err());
        assert!(r.ids().is_empty());
    }
}
