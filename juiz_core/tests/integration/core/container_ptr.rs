//! ContainerPtr (ContainerProcess の一覧を持つ) と ProcessPtr のテスト。
//! 0.11 までは juiz_sdk の tests/api/container.rs にあった (Process と ContainerPtr を juiz_core に移した、issue #753)

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use juiz_core::prelude::*;
use juiz_sdk::connections::ConnectionProfile;
use juiz_sdk::identifier::ProcessIdentifier;
use juiz_sdk::manifests::ProcessProfile;

struct Counter {
    value: i64,
}

fn counter_manifest() -> ContainerManifest {
    ContainerManifest::new("counter")
        .name("counter0")
        .add_int_arg("initial", "", 0)
}

/// コンテナに登録するためだけの最小のプロセス
#[derive(Debug)]
struct DummyProcess {
    id: ProcessIdentifier,
    purged: Arc<AtomicUsize>,
}

impl DummyProcess {
    fn new(name: &str, purged: Arc<AtomicUsize>) -> Self {
        Self {
            id: ProcessIdentifier::new_container_process_id(
                "core".into(),
                "core".into(),
                "get".into(),
                "counter0".into(),
                name.into(),
            ),
            purged,
        }
    }
}

impl Process for DummyProcess {
    fn call(&self, _args: RequestMap) -> JuizResult<ResponsePtr> {
        Ok(jvalue!(1).into())
    }
    fn is_updated(&self) -> JuizResult<bool> {
        Ok(false)
    }
    fn identifier(&self) -> ProcessIdentifier {
        self.id.clone()
    }
    fn profile(&self) -> JuizResult<ProcessProfile> {
        Ok(ProcessProfile::new(&self.id.name, "get"))
    }
    fn invoke<'b>(&self) -> JuizResult<ResponsePtr> {
        unimplemented!()
    }
    fn execute(&self) -> JuizResult<ResponsePtr> {
        unimplemented!()
    }
    fn push_by(&self, _arg_name: &str, _value: CapsulePtr) -> JuizResult<CapsulePtr> {
        unimplemented!()
    }
    fn get_output(&self) -> ResponsePtr {
        CapsulePtr::new()
    }
    fn notify_connected_from<'b>(
        &'b mut self,
        _source: ProcessPtr,
        _m: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        unimplemented!()
    }
    fn try_connect_to(
        &mut self,
        _target: ProcessPtr,
        _m: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        unimplemented!()
    }
    fn source_connections(&self) -> JuizResult<Vec<&Box<dyn SourceConnection>>> {
        Ok(vec![])
    }
    fn destination_connections(&self) -> JuizResult<Vec<&Box<dyn DestinationConnection>>> {
        Ok(vec![])
    }
    fn p_apply(&mut self, _arg_name: &str, _value: CapsulePtr) -> JuizResult<CapsulePtr> {
        unimplemented!()
    }
    fn purge(&mut self) -> JuizResult<()> {
        self.purged.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn openapi_spec(&self) -> JuizResult<Value> {
        Ok(jvalue!({}))
    }
}

#[test]
fn container_registers_finds_and_purges_processes() -> JuizResult<()> {
    let purged = Arc::new(AtomicUsize::new(0));
    let c = ContainerPtr::new(ContainerImpl::new(counter_manifest(), Box::new(Counter { value: 0 }))?);
    assert!(c.processes().is_empty());

    let p = ProcessPtr::new(DummyProcess::new("get0", purged.clone()));
    let id = p.identifier().to_string();
    c.register_process(p.clone())?;
    c.register_process(ProcessPtr::new(DummyProcess::new("get1", purged.clone())))?;
    assert_eq!(c.processes().len(), 2);

    // 識別子で検索できる
    let found = c
        .process(&id)
        .expect("process should be found by identifier");
    assert_eq!(found.identifier(), p.identifier());
    assert!(c
        .process("core://core/container_process/none::get:counter0")
        .is_none());
    assert!(c.process("unknown").is_none());

    c.purge_process(&id)?;
    assert_eq!(c.processes().len(), 1);
    assert!(c.purge_process(&id).is_err());

    // clear_processes は残っているプロセスを purge してから空にする
    c.clear_processes()?;
    assert!(c.processes().is_empty());
    assert_eq!(purged.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn process_ptr_locks_and_downcasts() -> JuizResult<()> {
    let purged = Arc::new(AtomicUsize::new(0));
    let p = ProcessPtr::new(DummyProcess::new("get0", purged.clone()));
    assert_eq!(
        p.lock()?
            .call(CapsuleMap::new())?
            .lock_as_value(|v| v.clone())?,
        jvalue!(1)
    );
    assert!(!p.lock()?.is_updated()?);
    p.lock_mut()?.purge()?;
    assert_eq!(purged.load(Ordering::SeqCst), 1);

    assert_eq!(
        p.downcast_and_then(|d: &DummyProcess| d.id.name.clone())?,
        "get0"
    );
    p.downcast_mut_and_then(|d: &mut DummyProcess| d.id.name = "renamed".to_owned())?;
    assert_eq!(p.lock()?.identifier().name, "renamed");
    // ProcessPtr の識別子は生成時のもののまま
    assert_eq!(p.identifier().name, "get0");
    assert!(format!("{:?}", p).contains("ProcessPtr"));
    Ok(())
}

#[test]
fn container_ptr_locks_and_downcasts() -> JuizResult<()> {
    let c = ContainerImpl::new(counter_manifest(), Box::new(Counter { value: 10 }))?;
    let id = c.identifier();
    let ptr = ContainerPtr::new(c);
    assert_eq!(ptr.identifier(), id);
    assert_eq!(ptr.lock()?.identifier(), id);
    {
        let mut guard = ptr.lock_mut()?;
        let inner = guard.downcast_mut::<ContainerImpl<Counter>>().unwrap();
        inner.value = 11;
    }
    assert_eq!(
        ptr.lock()?
            .downcast_ref::<ContainerImpl<Counter>>()
            .unwrap()
            .value,
        11
    );
    assert!(ptr
        .lock()?
        .downcast_ref::<ContainerImpl<String>>()
        .is_none());
    assert!(format!("{:?}", ptr).starts_with("ContainerPtr"));
    Ok(())
}

/// clone した ContainerPtr は同じ ContainerProcess の一覧を見る。Rust ABI のファクトリの中身からも作れる
#[test]
fn container_ptr_clones_share_processes() -> JuizResult<()> {
    let shared = juiz_sdk::containers::share_container(ContainerImpl::new(
        counter_manifest(),
        Box::new(Counter { value: 0 }),
    )?);
    let a = ContainerPtr::from_shared(shared.clone())?;
    let b = a.clone();
    a.register_process(ProcessPtr::new(DummyProcess::new("get0", Default::default())))?;
    assert_eq!(b.processes().len(), 1);
    assert!(std::sync::Arc::ptr_eq(a.shared(), &shared));
    assert_eq!(a.identifier(), shared.read().unwrap().identifier());
    Ok(())
}

#[test]
fn container_stack_factory_receives_parent() -> JuizResult<()> {
    let parent = ContainerPtr::new(ContainerImpl::new(
        counter_manifest(),
        Box::new(Counter { value: 100 }),
    )?);
    let stack = container_stack_factory(
        ContainerManifest::new("child").name("child0"),
        |_m: ContainerManifest, parent: ContainerPtr| -> JuizResult<Box<Counter>> {
            let v = parent
                .lock()?
                .downcast_ref::<ContainerImpl<Counter>>()
                .unwrap()
                .value;
            Ok(Box::new(Counter { value: v * 2 }))
        },
    );
    let child = (stack.1)(stack.0.clone(), parent)?;
    assert_eq!(
        child
            .lock()?
            .downcast_ref::<ContainerImpl<Counter>>()
            .unwrap()
            .value,
        200
    );
    assert_eq!(child.lock()?.profile()?.type_name, "child");
    Ok(())
}

