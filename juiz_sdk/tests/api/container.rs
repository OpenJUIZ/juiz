//! Container / ContainerImpl とファクトリ関数のテスト
//!
//! ContainerProcess の登録・ProcessPtr・ContainerPtr のテストは juiz_core (tests/integration/core/container_ptr.rs) にある (issue #753)

use juiz_sdk::containers::share_container;
use juiz_sdk::prelude::*;

struct Counter {
    value: i64,
}

fn counter_manifest() -> ContainerManifest {
    ContainerManifest::new("counter")
        .name("counter0")
        .add_int_arg("initial", "", 0)
}

#[test]
fn container_impl_derefs_to_user_struct() -> JuizResult<()> {
    let mut c = ContainerImpl::new(counter_manifest(), Box::new(Counter { value: 3 }))?;
    assert_eq!(c.value, 3);
    c.value += 1;
    assert_eq!(c.t.value, 4);
    assert_eq!(c.profile()?.instance_name(), "counter0");
    assert_eq!(c.profile()?.type_name, "counter");
    assert!(format!("{}", c).starts_with("ContainerImpl(identifier="));
    assert!(format!("{:?}", c).contains("User object."));
    Ok(())
}

#[test]
fn container_impl_requires_name() {
    assert!(ContainerImpl::new(
        ContainerManifest::new("counter"),
        Box::new(Counter { value: 0 })
    )
    .is_err());
}

fn add_one(args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!(args.get_int("a")? + 1).into())
}

#[test]
fn process_factory_wraps_function() -> JuizResult<()> {
    let f = process_factory(
        ProcessManifest::new("add_one").add_int_arg("a", "", 0),
        add_one,
    );
    assert_eq!(f.0.type_name, "add_one");
    let out = (f.1)(vec![("a", jvalue!(41))].into())?;
    assert_eq!(out.as_value(), Some(&jvalue!(42)));
    Ok(())
}

#[test]
fn container_factory_and_container_process_factory() -> JuizResult<()> {
    let cf = container_factory(
        counter_manifest(),
        |args: CapsuleMap| -> JuizResult<Box<Counter>> {
            Ok(Box::new(Counter {
                value: args.get_int("initial")?,
            }))
        },
    );
    assert_eq!(cf.0.type_name, "counter");
    let container = (cf.1)(cf.0.clone(), vec![("initial", jvalue!(5))].into())?;
    // コンストラクタのエラーはそのまま伝わる
    assert!((cf.1)(cf.0.clone(), CapsuleMap::new()).is_err());

    let increment = container_process_factory(
        ProcessManifest::new("increment").add_int_arg("by", "", 1),
        |c: &mut ContainerImpl<Counter>, args: CapsuleMap| -> JuizResult<Capsule> {
            c.value += args.get_int("by")?;
            Ok(jvalue!(c.value).into())
        },
    );
    let out = (increment.1)(&container, vec![("by", jvalue!(2))].into())?;
    assert_eq!(out.as_value(), Some(&jvalue!(7)));
    let out = (increment.1)(&container, vec![("by", jvalue!(3))].into())?;
    assert_eq!(out.as_value(), Some(&jvalue!(10)));

    // 型の違うコンテナに対して呼ぶとダウンキャストに失敗する
    let wrong = container_process_factory(
        ProcessManifest::new("wrong"),
        |_c: &mut ContainerImpl<String>, _args: CapsuleMap| -> JuizResult<Capsule> {
            Ok(Capsule::empty())
        },
    );
    assert!((wrong.1)(&container, CapsuleMap::new()).is_err());
    Ok(())
}

#[test]
fn shared_container_locks_and_downcasts() -> JuizResult<()> {
    let c = ContainerImpl::new(counter_manifest(), Box::new(Counter { value: 10 }))?;
    let id = c.identifier();
    let shared = share_container(c);
    assert_eq!(shared.read().unwrap().identifier(), id);
    shared
        .write()
        .unwrap()
        .downcast_mut::<ContainerImpl<Counter>>()
        .unwrap()
        .value = 11;
    let guard = shared.read().unwrap();
    assert_eq!(guard.downcast_ref::<ContainerImpl<Counter>>().unwrap().value, 11);
    assert!(guard.downcast_ref::<ContainerImpl<String>>().is_none());
    Ok(())
}

