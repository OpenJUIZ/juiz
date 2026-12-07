//! juiz コマンドを起動して叩くテスト (issue #222) で共有する道具。
//!
//! プラグインはワークスペースの cargo build で ../target/debug にできている前提 (scripts/test.sh)。
#![allow(dead_code)]

use assert_cmd::prelude::*;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::time::Duration;

pub use juiz_core::testing::{try_wait_until, wait_ok, wait_until};

/// juiz の起動を待つ上限。別プロセスの起動とプラグインの読み込みを含むので長め
pub const STARTUP: Duration = Duration::from_secs(60);

/// 起動した juiz をテストの終わりに止める。
///
/// Unix では SIGTERM で止めて、juiz が自分で終わるのを待つ (カバレッジの記録が書き出されるように)。
/// 終わらなければ kill する。
pub struct Daemon {
    child: Child,
    pub log: PathBuf,
}

impl Daemon {
    /// juiz を起動する。標準出力と標準エラーは log に書く
    pub fn spawn(args: &[&str], log: PathBuf) -> Daemon {
        let file = std::fs::File::create(&log).unwrap();
        let child = juiz()
            .args(args)
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .unwrap();
        Daemon { child, log }
    }

    /// 環境変数やカレントディレクトリを決めた cmd で juiz を起動する。標準出力と標準エラーは log に書く
    pub fn spawn_command(mut cmd: Command, log: PathBuf) -> Daemon {
        let file = std::fs::File::create(&log).unwrap();
        let child = cmd
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .unwrap();
        Daemon { child, log }
    }

    /// 子プロセスの pid
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// 子プロセスが終わるのを待つ (kill した後など)
    pub fn wait_exit(&mut self) {
        let _ = self.child.wait();
    }

    pub fn log_text(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// log に text が出るまで待つ
    pub fn wait_log(&self, text: &str) {
        if !try_wait_until(STARTUP, || self.log_text().contains(text)) {
            panic!("'{text}' did not appear. log:\n{}", self.log_text());
        }
    }

    /// f が真を返すまで待つ。[`STARTUP`] を過ぎたら log を添えて panic する
    pub fn wait_until(&self, what: &str, f: impl FnMut() -> bool) {
        if !try_wait_until(STARTUP, f) {
            panic!("timed out waiting for {what}. log:\n{}", self.log_text());
        }
    }

    /// f が Some を返すまで待ち、その値を返す。[`STARTUP`] を過ぎたら log を添えて panic する
    pub fn wait_for<T>(&self, what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let mut value = None;
        self.wait_until(what, || {
            value = f();
            value.is_some()
        });
        value.unwrap()
    }

    /// 止めて、終わるまで待つ。Unix では SIGTERM で正常に終わったかを返す
    pub fn stop(&mut self) -> bool {
        self.stop_with("TERM")
    }

    /// Unix では合図 `signal`(`TERM`・`HUP` など)で止めて、正常に終わったかを返す。終わらなければ kill する
    pub fn stop_with(&mut self, signal: &str) -> bool {
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .args([&format!("-{signal}"), &self.child.id().to_string()])
                .status();
            let mut status = None;
            if try_wait_until(Duration::from_secs(10), || {
                status = self.child.try_wait().ok().flatten();
                status.is_some()
            }) {
                return status.is_some_and(|s| s.success());
            }
        }
        #[cfg(not(unix))]
        let _ = signal;
        let _ = self.child.kill();
        let _ = self.child.wait();
        false
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            self.stop();
        }
    }
}

pub fn juiz() -> Command {
    Command::cargo_bin("juiz").unwrap()
}

/// ワークスペースの cargo build でできるプラグインの場所 (他のテストの "../target/debug" と同じ)。
/// cargo llvm-cov ではテストの実行ファイルが別の target にできるが、プラグインはここを使う
pub fn plugin_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("target")
        .join("debug")
}

/// conf に書くためのプラグインのディレクトリ (Windows でも / 区切り)
pub fn plugin_dir_str() -> String {
    plugin_dir().display().to_string().replace('\\', "/")
}

/// プラグインのファイル。名前は OS ごとに組み立てる (libfoo.so / libfoo.dylib / foo.dll)
pub fn plugin_file(name: &str) -> String {
    use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
    plugin_dir()
        .join(format!("{DLL_PREFIX}{name}{DLL_SUFFIX}"))
        .display()
        .to_string()
}

/// テストごとの作業ディレクトリ。前回の残りは消す
pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("juiz_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// juiz を実行して出力を返す
pub fn run(args: &[&str]) -> Output {
    juiz().args(args).output().unwrap()
}

/// juiz が失敗したことを確かめて、標準エラーを返す (issue #752)。
///
/// 失敗したときは終了コードが 1 で、エラーは標準エラーに `error: …` と書き、標準出力には書かない
pub fn expect_error(args: &[&str], out: Output) -> String {
    assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(stderr.contains("error: "), "{args:?}: {out:?}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("rror"), "{args:?}: {out:?}");
    stderr
}

/// juiz を実行し、失敗したことを確かめて標準エラーを返す ([`expect_error`])
pub fn run_err(args: &[&str]) -> String {
    expect_error(args, run(args))
}

/// juiz を実行し、成功したことを確かめて標準出力を返す
pub fn run_ok(args: &[&str]) -> String {
    let out = run(args);
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

pub fn path_str(p: &Path) -> &str {
    p.to_str().unwrap()
}
