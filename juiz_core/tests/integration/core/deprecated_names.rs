//! 0.10 までの Rust API の名前が 0.11 の間も使えること (リファクタリング Step 8、issue #751)
//!
//! 古い名前は `#[deprecated]` を付けて新しい名前を呼ぶだけ。ここでは「古い名前でビルドでき、
//! 新しい名前と同じものを返す」ことを確かめる。一覧は docs/refactoring/rust-api-renames-0.11.md。
#![allow(deprecated)]

use juiz_core::prelude::*;
use juiz_core::testing::TestSystem;

fn echo(_args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!(1).into())
}

fn build() -> JuizResult<System> {
    TestSystem::new("deprecated_names_test")
        .process_fn(ProcessManifest::new("deprecated_echo"), echo)
        .build()
}

#[test]
fn old_core_worker_names_reach_the_same_objects() -> JuizResult<()> {
    let system = build()?;
    let mut cb = system.core_broker().lock_mut()?;
    let worker = cb.worker_mut();

    let created = worker.create_process_ref(&ProcessManifest::new("deprecated_echo").name("p0"))?;
    let id: juiz_sdk::process_identifier::ProcessIdentifier = created.identifier().try_into()?;
    let by_old = worker.process_from_identifier(&id, false)?;
    let by_new = worker.process(&id, false)?;
    assert_eq!(by_old.identifier(), by_new.identifier());
    let by_name = worker.process_from_typename_and_name("deprecated_echo", "p0")?;
    assert_eq!(by_name.identifier(), by_new.identifier());
    assert_eq!(
        worker.any_process_from_identifier(&id, false)?.identifier(),
        by_new.identifier()
    );

    let destroyed = worker.destroy_process_ref(&id)?;
    assert_eq!(destroyed.identifier(), by_new.identifier());
    assert!(worker.process(&id, false).is_err());
    Ok(())
}

#[test]
fn old_system_builder_names_still_set_values() -> JuizResult<()> {
    let dir = std::env::temp_dir();
    let system = System::new(jvalue!({
        "name": "deprecated_names_builder_test",
        "option": { "http_broker": { "start": false } }
    }))?
    .set_working_dir(&dir)
    .start_http_broker(false);
    assert_eq!(system.get_working_dir(), Some(dir.clone()));
    assert_eq!(system.working_dir(), Some(dir));
    Ok(())
}

#[test]
fn old_identifier_paths_are_the_same_types() {
    let p: juiz_sdk::process_identifier::ProcessIdentifier =
        juiz_sdk::identifier::ProcessIdentifier::new_process_id(
            "core".to_owned(),
            "core".to_owned(),
            "t".to_owned(),
            "a".to_owned(),
        );
    let _: juiz_sdk::identifier::ProcessIdentifier = p;
    let t = juiz_sdk::topic_identifier::resolve_topic_name("ns", "topic").unwrap();
    assert_eq!(
        t,
        juiz_sdk::identifier::resolve_topic_name("ns", "topic").unwrap()
    );
}
