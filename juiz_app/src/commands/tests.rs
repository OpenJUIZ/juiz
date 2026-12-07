//! 結果を返す関数と表示する関数のテスト (issue #752)。
//!
//! System は juiz_core::testing::TestSystem で組む (HTTP ブローカーは立てない)。
//! juiz コマンドを起動して叩くテストは tests/cli にある。

use juiz_core::prelude::*;
use juiz_core::testing::TestSystem;

use super::process::{
    format_call_result, format_process_info, process_call, process_call_partial, process_info,
    process_list,
};
use super::{lines_text, run_once};
use crate::display::list::format_list;

fn inc(args: CapsuleMap) -> JuizResult<Capsule> {
    let a = args.get_int("arg1")?;
    Ok(jvalue!(a + 1).into())
}

fn build(name: &str) -> JuizResult<System> {
    TestSystem::new(name)
        .process_fn(
            ProcessManifest::new("cli_inc").add_int_arg("arg1", "", 10),
            inc,
        )
        .process("cli_inc", "inc0")
        .build()
}

const INC0: &str = "core://core/process/inc0::cli_inc";

#[test]
fn lines_text_adds_newlines() {
    assert_eq!(lines_text(Vec::<String>::new()), "");
    assert_eq!(lines_text(vec!["a".to_owned(), "b".to_owned()]), "a\nb\n");
}

#[test]
fn run_once_returns_the_value() -> JuizResult<()> {
    let n = run_once(build("cli_run_once_value")?, |_| Ok(42))?;
    assert_eq!(n, 42);
    Ok(())
}

#[test]
fn run_once_returns_the_error_of_the_command() -> JuizResult<()> {
    let e = run_once(build("cli_run_once_error")?, |_| -> JuizResult<()> {
        Err(juiz_core::anyhow::anyhow!("no such thing"))
    })
    .unwrap_err();
    // System::run_and_do_once の「User function ... failed.」は付けない
    assert_eq!(format!("{e:#}"), "no such thing");
    Ok(())
}

#[test]
fn process_list_returns_rows() -> JuizResult<()> {
    let rows = run_once(build("cli_process_list")?, |system| {
        process_list(system, false, true, None, true)
    })?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.identifier, INC0);
    assert_eq!(rows[0].entry.name, "inc0");
    // 普通の Process には詳細の行が無い
    assert!(rows[0].details.is_empty(), "{:?}", rows[0].details);
    assert_eq!(format_list(&rows, false), format!("[\"{INC0}\"]"));

    // ネームスペースで絞ると空
    let rows = run_once(build("cli_process_list_ns")?, |system| {
        process_list(system, true, true, Some("robot9"), false)
    })?;
    assert!(rows.is_empty());
    Ok(())
}

#[test]
fn process_info_returns_profile() -> JuizResult<()> {
    let profile = run_once(build("cli_process_info")?, |system| process_info(system, INC0))?;
    let id: String = profile.identifier().into();
    assert_eq!(id, INC0);
    let text = format_process_info(&profile);
    assert!(text.ends_with('\n'), "{text}");
    assert!(text.contains("cli_inc"), "{text}");
    Ok(())
}

#[test]
fn process_info_fails_for_unknown_process() -> JuizResult<()> {
    let r = run_once(build("cli_process_info_unknown")?, |system| {
        process_info(system, "core://core/process/zz::cli_inc")
    });
    assert!(r.is_err());
    // ID の形でなければ、それもエラー
    let r = run_once(build("cli_process_info_bad_id")?, |system| process_info(system, "zz"));
    assert!(r.is_err());
    Ok(())
}

#[test]
fn process_call_returns_value() -> JuizResult<()> {
    let v = run_once(build("cli_process_call")?, |system| {
        process_call(system, INC0, r#"{"arg1": 2}"#)
    })?;
    assert_eq!(v.lock_as_value(|v| v.as_i64())?, Some(3));
    assert_eq!(format_call_result(&v, false), "");
    assert!(format_call_result(&v, true).ends_with('\n'));

    // 省いた引数は既定値で補う (issue #83)
    let v = run_once(build("cli_process_call_partial")?, |system| {
        process_call_partial(system, INC0, "{}")
    })?;
    assert_eq!(v.lock_as_value(|v| v.as_i64())?, Some(11));

    // 引数が JSON でなければエラー
    let r = run_once(build("cli_process_call_bad_arg")?, |system| {
        process_call(system, INC0, "{arg1")
    });
    assert!(r.is_err());
    Ok(())
}
