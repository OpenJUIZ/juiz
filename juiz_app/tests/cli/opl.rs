//! `juiz opl` (juiz_opm のコマンド、https://github.com/OpenJUIZ/juiz_opm の decision 0021) のテスト
//!
//! 中身は juiz_opm が確かめているので、ここでは引数がそのまま渡ることと終了の状態だけを見る。
//! 図(`juiz opl draw`)は Graphviz が要るので試さない。

use crate::common::{juiz, path_str, run, temp_dir};

const CONF: &str = "name: opl_test
processes:
  - type_name: increment_process
    name: inc0
";

#[test]
fn opl_from_conf_and_check() {
    let dir = temp_dir("opl");
    let conf = dir.join("opl_test.conf");
    std::fs::write(&conf, CONF).unwrap();
    let opl = dir.join("opl_test.opl");
    let out = run(&["opl", "from-conf", path_str(&conf), "-o", path_str(&opl)]);
    assert!(out.status.success(), "{out:?}");
    let text = std::fs::read_to_string(&opl).unwrap();
    assert!(
        text.contains("\"inc0\" is a process [role: process, name: inc0, type: increment_process]."),
        "{text}"
    );
    let out = run(&["opl", "check", path_str(&opl)]);
    assert!(out.status.success(), "{out:?}");
    // 誤りのある OPL は 1 で終わる
    let bad = dir.join("bad.opl");
    std::fs::write(&bad, "\"p\" is a process [role: process, name: p, type: t].\n").unwrap();
    assert_eq!(run(&["opl", "check", path_str(&bad)]).status.code(), Some(1));
}

#[test]
fn opl_usage_and_version() {
    // --help と --version は juiz ではなく juiz_opm が受ける
    let out = juiz().args(["opl", "--help"]).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("juiz opl from-conf"));
    let out = run(&["opl", "--version"]);
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("juiz_opm "));
    // 命令なし・知らない命令は 2
    assert_eq!(run(&["opl"]).status.code(), Some(2));
    assert_eq!(run(&["opl", "nonsense"]).status.code(), Some(2));
}
