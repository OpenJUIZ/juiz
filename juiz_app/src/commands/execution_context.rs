//! `juiz ec` (実行コンテキストの一覧・start・stop)

use juiz_core::anyhow::anyhow;
use juiz_core::log;
use juiz_core::prelude::juiz_lock;
use juiz_core::utils::yaml_conf_load;
use std::path::Path;

use clap::Subcommand;
use juiz_core::prelude::*;

use super::with_server_system;
use crate::display::list::{format_list, list_rows, no_details, ListEntry, ListRow};
use crate::Args;

#[derive(Debug, Subcommand, Clone)]
pub(crate) enum EcSubCommands {
    /// List execution contexts
    #[clap(arg_required_else_help = false)]
    List {
        #[arg(
            short = 'f',
            default_value = "./juiz.conf",
            help = "Input system definition file path"
        )]
        filepath: String,

        #[arg(
            long = "namespace",
            help = "List only objects in this namespace and below (ex., robot1)"
        )]
        namespace: Option<String>,

        #[arg(long = "long", help = "Show namespace, name and type columns")]
        long: bool,
    },

    /// Start an execution context
    #[clap(arg_required_else_help = false)]
    Start {
        #[arg(help = "ID of Execution context")]
        identifier: String,

        #[arg(
            short = 'f',
            default_value = "./juiz.conf",
            help = "Input system definition file path"
        )]
        filepath: String,
    },

    /// Stop an execution context
    #[clap(arg_required_else_help = false)]
    Stop {
        #[arg(help = "ID of Execution context")]
        identifier: String,

        #[arg(
            short = 'f',
            default_value = "./juiz.conf",
            help = "Input system definition file path"
        )]
        filepath: String,
    },
}

pub(crate) fn on_execution_context(
    _manifest: Value,
    working_dir: &Path,
    subcommand: EcSubCommands,
    args: Args,
) -> JuizResult<()> {
    match subcommand {
        EcSubCommands::List {
            filepath,
            namespace,
            long,
        } => {
            log::trace!("ec list command is selected.");
            let manifest2 = yaml_conf_load(filepath.clone())?;
            let recursive = args.recursive;
            let rows = with_server_system(manifest2, working_dir, &args, |system| {
                ec_list(system, recursive, namespace.as_deref(), long)
            })?;
            println!("{}", format_list(&rows, long));
        }
        EcSubCommands::Start {
            identifier,
            filepath,
        } => {
            log::trace!("ec start command is selected.");
            let manifest2 = yaml_conf_load(filepath.clone())?;
            let server = args.server.clone();
            with_server_system(manifest2, working_dir, &args, |system| {
                ec_start_or_stop(system, &server, &identifier, true)
            })?;
        }
        EcSubCommands::Stop {
            identifier,
            filepath,
        } => {
            log::trace!("ec stop command is selected.");
            let manifest2 = yaml_conf_load(filepath.clone())?;
            let server = args.server.clone();
            with_server_system(manifest2, working_dir, &args, |system| {
                ec_start_or_stop(system, &server, &identifier, false)
            })?;
        }
    }
    Ok(())
}

/// 実行コンテキストの一覧
fn ec_list(
    system: &mut System,
    recursive: bool,
    namespace: Option<&str>,
    long: bool,
) -> JuizResult<Vec<ListRow>> {
    log::info!("ec_list() called");
    let ec_ids: Vec<Value> = system.ec_list(recursive)?;
    let mut entries: Vec<ListEntry> = Vec::new();
    for v in ec_ids.iter() {
        let id = v.as_str().ok_or_else(|| {
            anyhow!(JuizError::InvalidValueError {
                message: format!("execution context identifier must be a string, but {v}"),
            })
        })?;
        entries.push(id.try_into()?);
    }
    list_rows(entries, namespace, long, &no_details)
}

/// 識別子で指定した EC を start (start = true) または stop (start = false) する。
///
/// http://<host>:<port>/... の識別子はブローカープロキシ経由で起動中の juiz の EC を指す (issue #50)。
/// core://core/... の識別子はまずコマンド側のローカルシステムから探し、
/// 見つからなければ -s で指定したサーバー上の同じ EC として扱う。
fn ec_start_or_stop(system: &mut System, server: &str, id: &str, start: bool) -> JuizResult<Value> {
    let ec = {
        let mut core_broker = system.core_broker().lock_mut()?;
        let worker = core_broker.worker_mut();
        match worker.ec_proxy(&id.to_owned()) {
            Ok(ec) => ec,
            Err(e) => match server_identifier(server, id) {
                Some(remote_id) => worker.ec_proxy(&remote_id)?,
                None => return Err(e),
            },
        }
    };
    let mut ec = juiz_lock(&ec)?;
    if start {
        ec.start()
    } else {
        ec.stop()
    }
}

/// core://core/<path> を <server>/<path> に書き換える。core://core/ 以外の識別子では None。
fn server_identifier(server: &str, id: &str) -> Option<String> {
    let path = id.strip_prefix("core://core/")?;
    Some(format!("{}/{path}", server.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::server_identifier;

    #[test]
    fn server_identifier_rewrites_core_identifier() {
        assert_eq!(
            server_identifier(
                "http://127.0.0.1:8000",
                "core://core/execution_context/ec0::main_loop_ec"
            ),
            Some("http://127.0.0.1:8000/execution_context/ec0::main_loop_ec".to_owned())
        );
        assert_eq!(
            server_identifier(
                "http://127.0.0.1:8000/",
                "core://core/execution_context/ec0::main_loop_ec"
            ),
            Some("http://127.0.0.1:8000/execution_context/ec0::main_loop_ec".to_owned())
        );
    }

    #[test]
    fn server_identifier_keeps_other_identifiers() {
        assert_eq!(
            server_identifier(
                "http://127.0.0.1:8000",
                "http://127.0.0.1:8000/execution_context/ec0::main_loop_ec"
            ),
            None
        );
    }
}
