//! ExecutionContext の登録所 (issue #749)

use std::ops::Deref;
use std::sync::{Arc, Mutex};

use juiz_sdk::anyhow::Context;
use juiz_sdk::utils::manifest_util::type_name;

use crate::core::core_store::MutexObjectCollection;
use crate::ecs::{
    execution_context_function::ExecutionContextFunction,
    execution_context_holder_factory::ExecutionContextHolderFactory,
};
use crate::prelude::*;

pub type EcPtr = Arc<Mutex<dyn ExecutionContextFunction>>;

pub struct EcRegistry {
    inner: Box<MutexObjectCollection<dyn ExecutionContextFunction, ExecutionContextHolderFactory>>,
}

/// 一覧・Factory など、読むだけの操作はそのまま使う
impl Deref for EcRegistry {
    type Target =
        MutexObjectCollection<dyn ExecutionContextFunction, ExecutionContextHolderFactory>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl EcRegistry {
    pub fn new() -> Self {
        EcRegistry {
            inner: MutexObjectCollection::new("ecs"),
        }
    }

    pub fn clear(&mut self) -> JuizResult<()> {
        self.inner.clear()
    }

    pub fn register_factory(
        &mut self,
        f: Arc<Mutex<ExecutionContextHolderFactory>>,
    ) -> JuizResult<Arc<Mutex<ExecutionContextHolderFactory>>> {
        self.inner.register_factory(f)
    }

    /// `manifest` の type_name の Factory で EC を作って登録する。name が無ければ `<type_name>0` にする
    pub fn create(&mut self, manifest: Value) -> JuizResult<EcPtr> {
        let f = self.inner.factory(type_name(&manifest)?).or_else(|e| {
            log::error!("create_ec_ref({manifest:}) failed. Searching factory failed. Error({e:})");
            Err(e)
        })?;
        let ec = juiz_lock(f)?
            .create(precreate_check(manifest.clone())?)
            .or_else(|e| {
                log::error!("create_ec_ref({:}) failed. Error({e})", manifest);
                Err(e)
            })?;
        self.inner.register(ec)
    }

    pub fn get(&self, id: &Identifier) -> JuizResult<EcPtr> {
        self.inner.get(id)
    }

    pub fn profile(&self, id: &Identifier) -> JuizResult<Value> {
        lock_ec(&self.get(id)?, id, "profile")?.profile_full()
    }

    pub fn state(&self, id: &Identifier) -> JuizResult<Value> {
        Ok(jvalue!(lock_ec(&self.get(id)?, id, "get_state")?
            .get_state()?
            .to_string()))
    }

    pub fn start(&self, id: &Identifier) -> JuizResult<Value> {
        lock_ec(&self.get(id)?, id, "start")?.start()
    }

    pub fn stop(&self, id: &Identifier) -> JuizResult<Value> {
        lock_ec(&self.get(id)?, id, "stop")?.stop()
    }

    /// 止めてから登録を外し、止める前の profile を返す
    pub fn destroy(&mut self, id: &Identifier) -> JuizResult<Value> {
        let ec = self.get(id)?;
        let profile = {
            let mut ec = lock_ec(&ec, id, "destroy")?;
            ec.stop()?;
            ec.profile_full()?
        };
        self.inner.deregister_by_id(id)?;
        Ok(profile)
    }

    /// すべての EC を止めて登録を外す (Factory は残す)
    pub fn cleanup(&mut self) -> JuizResult<()> {
        for ec in self.inner.objects().values() {
            juiz_lock(ec)?.stop()?;
        }
        self.inner.cleanup_objects()
    }
}

fn lock_ec<'a>(
    ec: &'a EcPtr,
    id: &Identifier,
    what: &str,
) -> JuizResult<std::sync::MutexGuard<'a, dyn ExecutionContextFunction + 'static>> {
    juiz_lock(ec).with_context(|| format!("locking ec(id={id:}) in ec_{what}()"))
}

fn precreate_check(manifest: Value) -> JuizResult<Value> {
    log::trace!("precreate_check(manifest={manifest:}) called");
    gen_identifier(gen_name_if_noname(check_has_type_name(manifest)?)?).or_else(|e| {
        log::trace!("precreate_check() failed. Error({e})");
        Err(e)
    })
}

fn gen_name_if_noname(mut manifest: Value) -> JuizResult<Value> {
    if manifest.get("name").is_some() {
        return Ok(manifest);
    }
    let name = type_name(&manifest)?.to_string() + "0";
    get_hashmap_mut(&mut manifest)?.insert("name".to_string(), jvalue!(name));
    Ok(manifest)
}

fn gen_identifier(mut manifest: Value) -> JuizResult<Value> {
    let name = obj_get_str(&manifest, "name")?;
    let type_name = obj_get_str(&manifest, "type_name")?;
    let id = "core://".to_string() + name + ":" + type_name;
    get_hashmap_mut(&mut manifest)?.insert("identifier".to_string(), jvalue!(id));
    Ok(manifest)
}

fn check_has_type_name(manifest: Value) -> JuizResult<Value> {
    let _ = obj_get_str(&manifest, "type_name")?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry_with_timer_ec() -> EcRegistry {
        let mut r = EcRegistry::new();
        let f = crate::ecs::timer_ec::execution_context_factory().unwrap();
        r.register_factory(ExecutionContextHolderFactory::new(None, f).unwrap())
            .unwrap();
        r
    }

    #[test]
    fn create_start_stop_destroy() {
        let mut r = registry_with_timer_ec();
        let ec = r
            .create(jvalue!({"type_name": "TimerEC", "rate": 100.0}))
            .unwrap();
        let id = juiz_lock(&ec).unwrap().identifier().clone();
        // name が無ければ <type_name>0
        assert!(id.contains("TimerEC0"), "{id}");
        assert!(r.profile(&id).is_ok());
        assert_eq!(r.state(&id).unwrap(), jvalue!("STOPPED"));
        r.start(&id).unwrap();
        r.stop(&id).unwrap();
        r.destroy(&id).unwrap();
        assert!(r.get(&id).is_err());
    }

    #[test]
    fn same_name_is_rejected() {
        let mut r = registry_with_timer_ec();
        let m = jvalue!({"type_name": "TimerEC", "name": "ec0", "rate": 10.0});
        r.create(m.clone()).unwrap();
        assert!(r.create(m).is_err());
    }

    #[test]
    fn unknown_type_and_missing_type_name_are_errors() {
        let mut r = registry_with_timer_ec();
        assert!(r.create(jvalue!({"type_name": "NoSuchEC"})).is_err());
        assert!(r.create(jvalue!({"name": "x"})).is_err());
    }

    #[test]
    fn cleanup_stops_and_removes_all() {
        let mut r = registry_with_timer_ec();
        let ec = r
            .create(jvalue!({"type_name": "TimerEC", "rate": 100.0}))
            .unwrap();
        let id = juiz_lock(&ec).unwrap().identifier().clone();
        r.start(&id).unwrap();
        r.cleanup().unwrap();
        assert!(r.objects().is_empty());
        assert_eq!(
            juiz_lock(&ec).unwrap().get_state().unwrap().to_string(),
            "STOPPED"
        );
        // Factory は残る
        assert!(r.has_factory("TimerEC"));
    }
}
