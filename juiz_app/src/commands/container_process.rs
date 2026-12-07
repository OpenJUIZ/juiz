//! `juiz container-process` (ContainerProcess の一覧・profile・呼び出し)。呼び出しと表示は `process` と同じ

use std::path::Path;

use juiz_core::log;
use juiz_core::prelude::*;
use juiz_core::utils::yaml_conf_load;

use clap::Subcommand;

use super::process::{
    composite_details, format_call_result, format_process_info, process_call, process_call_partial,
    process_info,
};
use super::with_server_system;
use crate::display::list::{format_list, list_rows, ListEntry, ListRow};
use crate::Args;

#[derive(Debug, Subcommand, Clone)]
pub(crate) enum ContProcSubCommands {
    /// List container processes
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

    /// Show the profile of a container process
    #[clap(arg_required_else_help = false)]
    Info {
        #[arg(help = "ID of process")]
        identifier: String,
    },

    /// Call a container process with arguments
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

    /// Call a container process with some of the arguments. The others are taken from p_apply / push (or the defaults)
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

pub(crate) fn on_container_process(
    manifest: Value,
    working_dir: &Path,
    subcommand: ContProcSubCommands,
    args: Args,
) -> JuizResult<()> {
    let recursive = args.recursive;
    match subcommand {
        ContProcSubCommands::List {
            filepath,
            namespace,
            long,
        } => {
            log::trace!("container-process list command is selected.");
            let manifest2 = yaml_conf_load(filepath.clone())?;
            let rows = with_server_system(manifest2, working_dir, &args, |system| {
                container_process_list(system, recursive, namespace.as_deref(), long)
            })?;
            println!("{}", format_list(&rows, long));
        }
        ContProcSubCommands::Info { identifier } => {
            let profile =
                with_server_system(manifest, working_dir, &args, |system| process_info(system, &identifier))?;
            print!("{}", format_process_info(&profile));
        }
        ContProcSubCommands::Call {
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
        ContProcSubCommands::CallPartial {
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

/// ContainerProcess の一覧。`long` なら行の下に Composite の木などを添える
fn container_process_list(
    system: &mut System,
    recursive: bool,
    namespace: Option<&str>,
    long: bool,
) -> JuizResult<Vec<ListRow>> {
    log::trace!("container_process_list() called");
    let ids = system.container_process_list(recursive)?;
    let entries = ids.iter().map(ListEntry::from).collect();
    list_rows(entries, namespace, long, &|e| composite_details(system, e))
}
