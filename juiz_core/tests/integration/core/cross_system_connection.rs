//! 主系と副系の Process をつなぐ接続 (issue #775)

use juiz_core::prelude::*;
use juiz_core::testing::{SystemTestExt, TestSystem};
use juiz_sdk::connections::ConnectionProfile;
use juiz_sdk::identifier::ConnectionIdentifier;

fn increment(args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!(args.get_int("arg1")? + 1).into())
}

fn make_system(name: &str) -> TestSystem {
    TestSystem::new(name).http().process_fn(
        ProcessManifest::new("inc").add_int_arg("arg1", "", 0),
        increment,
    )
}

/// 主系 (`a`・`c`) と、それを親にした副系 (`b`・`a`) を起動する。
/// 副系にも主系と同じ名前の `a` を置き、名前だけで接続を取り違えないことも確かめる
fn run_two_systems(f: impl Fn(&System, &System) -> JuizResult<()>) -> JuizResult<()> {
    crate::common::logger::init();
    make_system("main")
        .process("inc", "a")
        .process("inc", "c")
        .build()?
        .run_and_do_once(|main| {
            make_system("sub")
                .conf("mastersystem", main.mastersystem_conf()?)
                .process("inc", "b")
                .process("inc", "a")
                .build()?
                .run_and_do_once(|sub| f(main, sub))
        })
}

fn core_id(name: &str) -> String {
    format!("core://core/process/{name}::inc")
}

/// 主系から見た副系の Process の ID (主系の process/list に出るもの)
fn sub_id(main: &System, name: &str) -> JuizResult<String> {
    let suffix = format!("/process/{name}::inc");
    let ids = main.core_broker().lock()?.process_list(true, None)?;
    Ok(ids
        .iter()
        .map(|id| id.to_string())
        .find(|id| id.starts_with("http://") && id.ends_with(&suffix))
        .expect("subsystem process not listed"))
}

fn manifest(
    kind: ConnectionType,
    src: &str,
    arg: &str,
    dst: &str,
) -> JuizResult<ConnectionManifest> {
    Ok(ConnectionManifest::new(
        kind,
        src.to_owned().try_into()?,
        arg.to_owned(),
        dst.to_owned().try_into()?,
    ))
}

/// 管理画面と同じく、HTTP で主系へ送る
fn create(main: &System, m: &ConnectionManifest) -> JuizResult<ConnectionProfile> {
    juiz_write(&main.http_proxy()?)?.connection_create(m)
}

fn destroy(main: &System, c: ConnectionProfile) -> JuizResult<ConnectionProfile> {
    let id: ConnectionIdentifier = c.into();
    juiz_write(&main.http_proxy()?)?.connection_destroy(&id)
}

fn connections(s: &System) -> JuizResult<Vec<String>> {
    let ids = s.core_broker().lock()?.connection_list(false)?;
    Ok(ids.into_iter().map(|id| id.into()).collect())
}

fn assert_no_connections(main: &System, sub: &System) -> JuizResult<()> {
    assert_eq!(connections(main)?, Vec::<String>::new(), "main");
    assert_eq!(connections(sub)?, Vec::<String>::new(), "sub");
    Ok(())
}

/// `name` の arg1 に入っている値
fn arg1(s: &System, name: &str) -> JuizResult<Option<Value>> {
    let profile = s
        .core_broker()
        .lock()?
        .process_profile(&core_id(name).try_into()?)?;
    Ok(profile.argument_values.get("arg1").cloned())
}

/// `name` の arg1 に値を入れて実行する
fn execute_with(s: &System, name: &str, value: i64) -> JuizResult<()> {
    let proxy = s.http_proxy()?;
    let id = core_id(name).try_into()?;
    juiz_write(&proxy)?.process_p_apply(&id, "arg1", jvalue!(value).into())?;
    juiz_borrow(&proxy)?.process_execute(&id)?;
    Ok(())
}

#[test]
fn push_and_apply_flow_from_main_to_sub() -> JuizResult<()> {
    run_two_systems(|main, sub| {
        for (kind, value) in [(ConnectionType::Push, 10), (ConnectionType::Apply, 20)] {
            let m = manifest(kind, &core_id("a"), "arg1", &sub_id(main, "b")?)?;
            let c = create(main, &m)?;
            assert_eq!(connections(main)?.len(), 1);
            assert_eq!(connections(sub)?.len(), 1);
            execute_with(main, "a", value)?;
            assert_eq!(arg1(sub, "b")?, Some(jvalue!(value + 1)));
            destroy(main, c)?;
            assert_no_connections(main, sub)?;
        }
        Ok(())
    })
}

#[test]
fn push_and_apply_flow_from_sub_to_main() -> JuizResult<()> {
    run_two_systems(|main, sub| {
        for (kind, value) in [(ConnectionType::Push, 10), (ConnectionType::Apply, 20)] {
            let m = manifest(kind, &sub_id(main, "b")?, "arg1", &core_id("a"))?;
            let c = create(main, &m)?;
            assert_eq!(connections(main)?.len(), 1);
            assert_eq!(connections(sub)?.len(), 1);
            execute_with(sub, "b", value)?;
            assert_eq!(arg1(main, "a")?, Some(jvalue!(value + 1)));
            destroy(main, c)?;
            assert_no_connections(main, sub)?;
        }
        Ok(())
    })
}

/// 主系 → 副系 → 主系 と push が続いても止まらない
#[test]
fn push_goes_through_sub_and_back_to_main() -> JuizResult<()> {
    run_two_systems(|main, sub| {
        let b = sub_id(main, "b")?;
        create(
            main,
            &manifest(ConnectionType::Push, &core_id("a"), "arg1", &b)?,
        )?;
        create(
            main,
            &manifest(ConnectionType::Push, &b, "arg1", &core_id("c"))?,
        )?;
        execute_with(main, "a", 1)?;
        assert_eq!(arg1(sub, "b")?, Some(jvalue!(2)));
        assert_eq!(arg1(main, "c")?, Some(jvalue!(3)));
        Ok(())
    })
}

/// 引数名の誤りで片側が失敗したら、どちらの系にも接続を残さない
#[test]
fn failed_connection_leaves_nothing_on_either_side() -> JuizResult<()> {
    run_two_systems(|main, sub| {
        let b = sub_id(main, "b")?;
        for (src, dst) in [(core_id("a"), b.clone()), (b.clone(), core_id("a"))] {
            let m = manifest(ConnectionType::Push, &src, "no_such_arg", &dst)?;
            assert!(create(main, &m).is_err());
            assert_no_connections(main, sub)?;
        }
        // 相手の系に無い Process
        let missing = b.replace("/b::", "/missing::");
        for (src, dst) in [
            (core_id("a"), missing.clone()),
            (missing.clone(), core_id("a")),
        ] {
            let m = manifest(ConnectionType::Push, &src, "arg1", &dst)?;
            assert!(create(main, &m).is_err());
            assert_no_connections(main, sub)?;
        }
        Ok(())
    })
}

/// 系をまたぐ pull はまだ動かないので、つながずに理由の分かるエラーにする
#[test]
fn pull_between_systems_is_rejected() -> JuizResult<()> {
    run_two_systems(|main, sub| {
        let b = sub_id(main, "b")?;
        for (src, dst) in [(core_id("a"), b.clone()), (b.clone(), core_id("a"))] {
            let e = create(main, &manifest(ConnectionType::Pull, &src, "arg1", &dst)?)
                .expect_err("pull must be rejected");
            assert!(
                format!("{e:#}").contains("pull connection between Systems is not supported"),
                "{e:#}"
            );
            assert_no_connections(main, sub)?;
        }
        Ok(())
    })
}

/// 副系に同じ名前の Process があっても、外すのは指定した接続だけ
#[test]
fn destroy_keeps_connection_to_process_with_same_name() -> JuizResult<()> {
    run_two_systems(|main, sub| {
        let local = create(
            main,
            &manifest(ConnectionType::Push, &core_id("c"), "arg1", &core_id("a"))?,
        )?;
        let cross = create(
            main,
            &manifest(
                ConnectionType::Push,
                &core_id("c"),
                "arg1",
                &sub_id(main, "a")?,
            )?,
        )?;
        destroy(main, cross)?;
        assert_eq!(connections(sub)?, Vec::<String>::new());
        let local: ConnectionIdentifier = local.into();
        let local: String = local.into();
        assert_eq!(connections(main)?, vec![local]);
        Ok(())
    })
}

/// conf の `connections` に相手の系の ID を書いた接続と、ContainerProcess への push・apply
#[test]
fn conf_connection_and_container_process_receive_values() -> JuizResult<()> {
    crate::common::logger::init();
    let path = "../target/debug";
    make_system("main")
        .process("inc", "a")
        .build()?
        .run_and_do_once(|main| {
            make_system("sub")
                .conf("mastersystem", main.mastersystem_conf()?)
                .conf(
                    "plugins",
                    jvalue!({
                        "process_factories": { "increment_process": { "path": path } },
                        "container_factories": {
                            "example_container": {
                                "path": path,
                                "processes": { "example_container_increment": { "path": path } }
                            }
                        }
                    }),
                )
                .conf(
                    "processes",
                    jvalue!([{ "type_name": "increment_process", "name": "inc0" }]),
                )
                .conf(
                    "containers",
                    jvalue!([{
                        "type_name": "example_container", "name": "c0",
                        "processes": [{ "type_name": "example_container_increment", "name": "c0inc" }]
                    }]),
                )
                .conf(
                    "connections",
                    jvalue!([manifest(
                        ConnectionType::Push,
                        "core://core/process/inc0::increment_process",
                        "arg1",
                        &format!("http://localhost:{}/process/a::inc", main.http_port()?),
                    )?]),
                )
                .build()?
                .run_and_do_once(|sub| {
                    // conf の接続: 副系 → 主系
                    assert_eq!(connections(main)?.len(), 1);
                    let inc0 = "core://core/process/inc0::increment_process".try_into()?;
                    let proxy = sub.http_proxy()?;
                    juiz_write(&proxy)?.process_p_apply(&inc0, "arg1", jvalue!(5).into())?;
                    juiz_borrow(&proxy)?.process_execute(&inc0)?;
                    assert_eq!(arg1(main, "a")?, Some(jvalue!(6)));

                    // 主系の Process → 副系の ContainerProcess
                    let core_c0inc =
                        "core://core/container_process/c0inc::example_container_increment:c0";
                    let c0inc = core_c0inc.replace(
                        "core://core",
                        &format!("http://{}", sub.http_address()?),
                    );
                    for (kind, value) in [(ConnectionType::Push, 1), (ConnectionType::Apply, 2)] {
                        let c = create(main, &manifest(kind, &core_id("a"), "arg1", &c0inc)?)?;
                        execute_with(main, "a", value)?;
                        let profile = sub
                            .core_broker()
                            .lock()?
                            .container_process_profile(&core_c0inc.try_into()?)?;
                        assert_eq!(profile.argument_values.get("arg1"), Some(&jvalue!(value + 1)));
                        destroy(main, c)?;
                        // 残るのは conf の接続だけ
                        assert_eq!(connections(main)?.len(), 1);
                        assert_eq!(connections(sub)?.len(), 1);
                    }
                    Ok(())
                })
        })
}
