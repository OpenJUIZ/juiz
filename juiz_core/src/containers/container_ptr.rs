//! ホストが持つ Container の参照 (0.11 までは juiz_sdk::containers::ContainerPtr、issue #753)。
//!
//! 中身 ([`SharedContainer`]) に加えて、その Container に登録された ContainerProcess の一覧を持つ。
//! 一覧は 0.11 まで Container のトレイト (ContainerImpl) が持っていたが、ProcessPtr はホストだけの型なので、
//! juiz_sdk を Process に依存させないためにこちらへ移した。clone しても同じ中身・同じ一覧を指す。

use std::collections::HashMap;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::{
    brokers::unsupported_by_proxy,
    containers::ContainerProxy,
    prelude::*,
    processes::ProcessPtr,
};
use juiz_sdk::{
    anyhow::{self, anyhow},
    containers::{share_container, SharedContainer},
    geometry::{Pose, PoseStamped, Transform, TransformStamped},
    transformations::{ContainerPoseHandle, ContainerPoseReader, PoseStatePtr, TransformationsRegistry},
};

#[derive(Clone)]
pub struct ContainerPtr {
    identifier: ContainerIdentifier,
    ptr: SharedContainer,
    /// ContainerImpl と同じ ContainerPose の口。Container のロックを取らずに使える (§9.1)
    pose: ContainerPoseHandle,
    /// この Container に登録された ContainerProcess (識別子の文字列 → ProcessPtr)
    processes: Arc<RwLock<HashMap<String, ProcessPtr>>>,
    /// 別 System の Container の代理 (ContainerProxy) か。代理には ContainerProcess を登録できない (issue #745)
    remote: bool,
}

impl std::fmt::Debug for ContainerPtr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContainerPtr")
            .field("identifier", &self.identifier)
            .finish()
    }
}

impl ContainerPtr {
    pub fn new(container: impl Container) -> Self {
        let remote = (&container as &dyn Container).is::<ContainerProxy>();
        ContainerPtr {
            identifier: container.identifier().clone(),
            pose: container.pose_handle(),
            ptr: share_container(container),
            processes: Default::default(),
            remote,
        }
    }

    /// Rust ABI のファクトリが作った中身を包む
    pub fn from_shared(shared: SharedContainer) -> JuizResult<Self> {
        let (identifier, pose, remote) = {
            let c = shared.read().map_err(|_| lock_error())?;
            (c.identifier(), c.pose_handle(), c.is::<ContainerProxy>())
        };
        Ok(ContainerPtr {
            identifier,
            pose,
            ptr: shared,
            processes: Default::default(),
            remote,
        })
    }

    /// 中身。Rust ABI の ContainerProcess の関数に渡す
    pub fn shared(&self) -> &SharedContainer {
        &self.ptr
    }

    /// 名前か ID で、登録された ContainerProcess を探す
    pub fn process(&self, name_or_id: &str) -> Option<ProcessPtr> {
        let processes = self.processes.read().ok()?;
        for (k, p) in processes.iter() {
            if k == name_or_id {
                return Some(p.clone());
            }
            if let Ok(s) = IdentifierStruct::try_from(name_or_id.to_owned()) {
                if s.object_name == name_or_id {
                    return Some(p.clone());
                }
            }
        }
        None
    }

    /// 登録された ContainerProcess
    pub fn processes(&self) -> Vec<ProcessPtr> {
        match self.processes.read() {
            Ok(m) => m.values().cloned().collect(),
            Err(_) => Vec::new(),
        }
    }

    /// ContainerProcess を登録する
    pub fn register_process(&self, p: ProcessPtr) -> JuizResult<ProcessPtr> {
        if self.remote {
            return Err(unsupported_by_proxy("ContainerPtr::register_process"));
        }
        let id = p.identifier().to_string();
        self.processes_mut()?.insert(id, p.clone());
        Ok(p)
    }

    /// 登録された ContainerProcess を外す (purge はしない)
    pub fn purge_process(&self, name_or_id: &str) -> JuizResult<()> {
        log::trace!("ContainerPtr({})::purge_process({}) called", self.identifier, name_or_id);
        if self.remote {
            return Err(unsupported_by_proxy("ContainerPtr::purge_process"));
        }
        match self.process(name_or_id) {
            Some(p) => {
                self.processes_mut()?.remove(&p.identifier().to_string());
                Ok(())
            }
            None => {
                log::error!("purge_process({}) failed. Process is None.", name_or_id);
                Err(anyhow::Error::from(JuizError::ObjectCanNotFoundByIdError {
                    id: name_or_id.to_owned(),
                }))
            }
        }
    }

    /// 登録された ContainerProcess をすべて purge してから一覧を空にする
    pub fn clear_processes(&self) -> JuizResult<()> {
        log::trace!("ContainerPtr({})::clear_processes() called", self.identifier);
        if self.remote {
            return Err(unsupported_by_proxy("ContainerPtr::clear_processes"));
        }
        let mut processes = self.processes_mut()?;
        for (_k, p) in processes.iter() {
            p.lock_mut()?.purge()?;
        }
        processes.clear();
        Ok(())
    }

    fn processes_mut(&self) -> JuizResult<RwLockWriteGuard<'_, HashMap<String, ProcessPtr>>> {
        self.processes.write().map_err(|_| lock_error())
    }

    /// ContainerPose の口 (ContainerImpl と同じものを指す)。Container のロックは取らない
    pub fn pose_handle(&self) -> ContainerPoseHandle {
        self.pose.clone()
    }

    /// この Container の PoseState。Container のロックは取らない
    pub fn pose_state(&self) -> PoseStatePtr {
        self.pose.state()
    }

    /// ContainerPose の読み出しだけの口 (§14)
    pub fn pose_reader(&self) -> ContainerPoseReader {
        self.pose.reader()
    }

    /// System に登録したときに Transformations 登録所への口をつなぐ (§9.1)。Container のロックは取らない
    pub fn attach_transformations(
        &self,
        registry: std::sync::Weak<dyn TransformationsRegistry>,
    ) -> JuizResult<()> {
        self.pose.attach(registry)
    }

    /// Transformations 登録所から外す
    pub fn detach_transformations(&self) -> JuizResult<()> {
        self.pose.detach()
    }

    /// 基準 `reference` から見たこの Container の ContainerPose (§7.1)。Container のロックは取らない
    pub fn pose(&self, reference: &str) -> JuizResult<PoseStamped> {
        self.pose.pose(reference)
    }

    /// 別の Container `target` の、基準 `reference` から見た ContainerPose (§7.4)。Container のロックは取らない
    pub fn lookup(&self, target: &str, reference: &str) -> JuizResult<PoseStamped> {
        self.pose.lookup(target, reference)
    }

    /// この Container から Transform (`source` → `destination`) の値を書く (§7.5、#410)。Container のロックは取らない
    pub fn set_transform(
        &self,
        source: &str,
        destination: &str,
        value: &Transform,
    ) -> JuizResult<TransformStamped> {
        self.pose.set_transform(source, destination, value)
    }

    /// この Container を基準 `reference` から見て `pose` にする (§7.2)。Container のロックは取らない
    pub fn set_pose(&self, reference: &str, pose: &Pose) -> JuizResult<PoseStamped> {
        self.pose.set_pose(reference, pose)
    }

    pub fn identifier(&self) -> ContainerIdentifier {
        self.identifier.clone()
    }

    pub fn lock(&self) -> JuizResult<RwLockReadGuard<dyn Container>> {
        self.ptr.read().or_else(|_| {
            Err(lock_error())
        })
    }

    pub fn lock_mut(&self) -> JuizResult<RwLockWriteGuard<dyn Container>> {
        self.ptr.write().or_else(|_| {
            Err(lock_error())
        })
    }
}

fn lock_error() -> anyhow::Error {
    anyhow!(JuizError::ObjectLockError {
        target: "ContainerPtr".to_owned()
    })
}
