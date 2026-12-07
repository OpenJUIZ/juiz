//! System を立てて動くサブコマンド (`juiz process`・`container`・`connection`・`ec`・`composite`・
//! `transform`・`anchor`・`type`・`idl ... --from-system`)。
//!
//! どのサブコマンドも「結果を返す関数」と「表示する関数」に分ける (issue #752):
//!
//! - 結果を返す関数は System を立てて調べたり変えたりし、結果を値で返す。表示はしない。
//!   失敗は `Err` で返す (表示して `Ok` にしない)。
//! - 表示する関数は結果を文字列にする (System を使わない)。
//! - `on_*` は両方を呼んで標準出力に書くだけにする。エラーは [`crate::main_with_args`] が
//!   標準エラーに `error: …` と書き、終了コードを 1 にする。

pub(crate) mod composite;
pub(crate) mod connection;
pub(crate) mod container;
pub(crate) mod container_model;
pub(crate) mod container_process;
pub(crate) mod execution_context;
pub(crate) mod process;
pub(crate) mod transformations;
pub(crate) mod types;

use std::path::Path;
use std::sync::{Arc, RwLock};

use juiz_core::prelude::*;

use crate::Args;

/// サブコマンドのための System を立て、`f` を一度だけ呼んで、その結果を返す。
///
/// `f` が失敗しても System は止めて片付けてから、`f` のエラーを返す
/// (`System::run_and_do_once` は関数が失敗すると止めずに戻るため、結果はここで受け取る)。
pub(crate) fn with_system<T>(
    manifest: Value,
    working_dir: &Path,
    args: &Args,
    f: impl FnOnce(&mut System) -> JuizResult<T>,
) -> JuizResult<T> {
    let system = System::new(manifest)?
        .with_working_dir(working_dir)
        .with_http_broker(args.with_http_broker)
        .setup()?;
    run_once(system, f)
}

/// [`with_system`] と同じ。ただし `-s` のサーバーを System のブローカープロキシに足してから `f` を呼ぶ
/// (サーバーの Process などを ID で引くため)
pub(crate) fn with_server_system<T>(
    manifest: Value,
    working_dir: &Path,
    args: &Args,
    f: impl FnOnce(&mut System) -> JuizResult<T>,
) -> JuizResult<T> {
    let system = System::new(manifest)?
        .with_working_dir(working_dir)
        .with_http_broker(args.with_http_broker)
        .setup()?
        .with_broker_proxy(Some(args.server.clone()))?;
    run_once(system, f)
}

/// System を立て、`-s` のサーバーの BrokerProxy で `f` を呼んで、その結果を返す
pub(crate) fn with_server_proxy<T>(
    manifest: Value,
    working_dir: &Path,
    args: &Args,
    f: impl FnOnce(&mut dyn BrokerProxy) -> JuizResult<T>,
) -> JuizResult<T> {
    let server = args.server.clone();
    with_system(manifest, working_dir, args, |system| {
        let proxy = server_proxy(system, &server)?;
        let mut proxy = juiz_write(&proxy)?;
        f(&mut *proxy)
    })
}

/// `-s` で指定したサーバーへの BrokerProxy
pub(crate) fn server_proxy(
    system: &mut System,
    server: &str,
) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
    let id_struct = IdentifierStruct::new_broker_id(server.to_owned())?;
    system.create_broker_proxy(&jvalue!({
        "identifier": server,
        "type_name": id_struct.broker_type_name,
        "name": id_struct.broker_name,
    }))
}

/// `system.run_and_do_once` で `f` を呼び、System を止めてから `f` の結果を返す
fn run_once<T>(mut system: System, f: impl FnOnce(&mut System) -> JuizResult<T>) -> JuizResult<T> {
    let mut result = None;
    let ran = system.run_and_do_once(|system| {
        result = Some(f(system));
        Ok(())
    });
    match result {
        // f の失敗を、止めるときの失敗より先に知らせる
        Some(Err(e)) => Err(e),
        Some(Ok(value)) => ran.map(|_| value),
        // f を呼ぶ前に失敗した
        None => Err(ran.err().unwrap_or_else(|| {
            juiz_core::anyhow::anyhow!("the system did not run the command")
        })),
    }
}

/// 表示の行を、1 行ずつ改行を付けてつなぐ (最後の行にも付ける)。行が無ければ空
pub(crate) fn lines_text(lines: impl IntoIterator<Item = String>) -> String {
    lines.into_iter().map(|l| l + "\n").collect()
}

#[cfg(test)]
mod tests;
