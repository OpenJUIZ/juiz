//! `juiz process` (Process の一覧・profile・呼び出し)。`juiz container-process` も呼び出しと表示はここを使う

use juiz_core::log;
use juiz_core::utils::yaml_conf_load;
use std::path::Path;

use juiz_core::prelude::*;

use clap::Subcommand;

use super::{lines_text, with_server_system};
use crate::display::composition::{process_details, process_lines};
use crate::display::list::{format_list, list_rows, ListEntry, ListRow};
use crate::Args;
use juiz_sdk::identifier::ProcessIdentifier;

#[derive(Debug, Subcommand, Clone)]
pub(crate) enum ProcSubCommands {
    /// List processes
    #[clap(arg_required_else_help = false)]
    List {
        #[arg(short = 'a', help = "Any process includes")]
        any_process: bool,

        #[arg(
            long = "namespace",
            help = "List only objects in this namespace and below (ex., robot1)"
        )]
        namespace: Option<String>,

        #[arg(long = "long", help = "Show namespace, name and type columns")]
        long: bool,

        #[arg(
            short = 'f',
            default_value = "./juiz.conf",
            help = "Input system definition file path"
        )]
        filepath: String,
    },

    /// Show the profile of a process
    #[clap(arg_required_else_help = false)]
    Info {
        #[arg(help = "ID of process")]
        identifier: String,
    },

    /// Call a process with arguments
    #[clap(arg_required_else_help = false)]
    Call {
        #[arg(help = "ID of process")]
        identifier: String,

        #[arg(help = "Argument")]
        argument: String,

        #[arg(short = 'o', help = "Output Filename")]
        fileout: Option<String>,

        #[arg(short = 'p', long, help = "Print Output")]
        print: bool,
    },

    /// Call a process with some of the arguments. The others are taken from p_apply / push (or the defaults)
    #[clap(arg_required_else_help = false)]
    CallPartial {
        #[arg(help = "ID of process")]
        identifier: String,

        #[arg(
            default_value = "{}",
            help = "Arguments to pass (the others are not changed)"
        )]
        argument: String,

        #[arg(short = 'p', long, help = "Print Output")]
        print: bool,
    },
}

pub(crate) fn on_process(
    manifest: Value,
    working_dir: &Path,
    subcommand: ProcSubCommands,
    args: Args,
) -> JuizResult<()> {
    let recursive = args.recursive;
    match subcommand {
        ProcSubCommands::List {
            any_process,
            filepath,
            namespace,
            long,
        } => {
            log::trace!("process list command is selected. args={args:?}");
            let manifest2 = yaml_conf_load(filepath.clone())?;
            let rows = with_server_system(manifest2, working_dir, &args, |system| {
                process_list(system, any_process, recursive, namespace.as_deref(), long)
            })?;
            println!("{}", format_list(&rows, long));
        }
        ProcSubCommands::Info { identifier } => {
            let profile =
                with_server_system(manifest, working_dir, &args, |system| process_info(system, &identifier))?;
            print!("{}", format_process_info(&profile));
        }
        ProcSubCommands::Call {
            identifier,
            argument,
            fileout: _,
            print,
        } => {
            let value = with_server_system(manifest, working_dir, &args, |system| {
                process_call(system, &identifier, &argument)
            })?;
            print!("{}", format_call_result(&value, print));
        }
        ProcSubCommands::CallPartial {
            identifier,
            argument,
            print,
        } => {
            let value = with_server_system(manifest, working_dir, &args, |system| {
                process_call_partial(system, &identifier, &argument)
            })?;
            print!("{}", format_call_result(&value, print));
        }
    }
    Ok(())
}

/// Process の一覧 (`any_process` なら ContainerProcess も)。`long` なら行の下に Composite の木などを添える
pub(crate) fn process_list(
    system: &mut System,
    any_process: bool,
    recursive: bool,
    namespace: Option<&str>,
    long: bool,
) -> JuizResult<Vec<ListRow>> {
    let ids = if any_process {
        system.any_process_list(recursive)?
    } else {
        system.process_list(recursive)?
    };
    let entries = ids.iter().map(ListEntry::from).collect();
    list_rows(entries, namespace, long, &|e| composite_details(system, e))
}

/// 一覧の行の下に出す Composite の式の木 (issue #170)
pub(crate) fn composite_details(system: &System, e: &ListEntry) -> Vec<String> {
    match ProcessIdentifier::try_from(e.identifier.clone()) {
        Ok(id) => process_details(system, &id),
        Err(_) => Vec::new(),
    }
}

/// Process (ContainerProcess を含む) を ID で引く
fn any_process(system: &mut System, id: &str) -> JuizResult<ProcessPtr> {
    let pid = id.to_owned().try_into()?;
    system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .any_process(&pid, true)
}

/// Process (ContainerProcess を含む) の profile
pub(crate) fn process_info(system: &mut System, id: &str) -> JuizResult<ProcessProfile> {
    let p = any_process(system, id)?;
    let profile = p.lock()?.profile()?;
    Ok(profile)
}

/// `info` の表示。profile と、その下に readonly の印 (issue #377) と Composite の中身 (issue #170)
pub(crate) fn format_process_info(profile: &ProcessProfile) -> String {
    let mut s = format!("{profile}\n");
    s.push_str(&lines_text(process_lines(profile).into_iter().map(|l| format!("  {l}"))));
    s
}

/// 引数 (JSON) を渡して呼び出し、戻り値を返す
pub(crate) fn process_call(system: &mut System, id: &str, arg: &str) -> JuizResult<ResponsePtr> {
    let p = any_process(system, id)?;
    let argv = load_str(arg)?;
    let value = p.lock()?.call(argv.try_into()?)?;
    Ok(value)
}

/// 一部の引数だけで呼び出す (issue #83)。省いた引数は p_apply・push 済みの値か既定値で補われる
pub(crate) fn process_call_partial(system: &mut System, id: &str, arg: &str) -> JuizResult<ResponsePtr> {
    let p = any_process(system, id)?;
    let argv = load_str(arg)?;
    let value = p.lock()?.call_partial(argv.try_into()?)?;
    Ok(value)
}

/// `call`・`call-partial` の表示。`-p` が無ければ何も出さない
pub(crate) fn format_call_result(value: &ResponsePtr, print: bool) -> String {
    if print {
        format!("{value}\n")
    } else {
        String::new()
    }
}
