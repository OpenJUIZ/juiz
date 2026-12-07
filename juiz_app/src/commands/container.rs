//! `juiz container` (Container の一覧・profile・削除。pose は transformations、model は container_model)

use std::path::Path;

use juiz_core::log;
use juiz_core::prelude::*;
use juiz_core::utils::yaml_conf_load;

use clap::Subcommand;

use super::container_model::{self, SetModelOptions};
use super::{lines_text, transformations, with_server_system};
use crate::display::composition::{container_details, slots_lines};
use crate::display::list::{format_list, list_rows, ListEntry, ListRow};
use crate::Args;

#[derive(Debug, Subcommand, Clone)]
pub(crate) enum ContSubCommands {
    /// List containers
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

    /// Show the profile of a container
    #[clap(arg_required_else_help = false)]
    Info {
        #[arg(help = "ID of container")]
        identifier: String,
    },

    /// Read the ContainerPose seen from a reference Container, or write it with --set
    #[clap(arg_required_else_help = true)]
    Pose {
        #[arg(help = "Container: ID or name (ex., base0, robot1/base0)")]
        identifier: String,

        #[arg(long = "reference", short = 'r', help = "Reference Container: ID or name (ex., map)")]
        reference: String,

        #[arg(
            long = "set",
            help = "Write the pose (JSON of juiz_std.geometry.Pose, ex., '{\"position\": {\"x\": 1, \"y\": 0, \"z\": 0}, \"orientation\": {\"x\": 0, \"y\": 0, \"z\": 0, \"w\": 1}}')"
        )]
        set: Option<String>,
    },

    /// Show the PoseState of a Container (the poses from each Anchor) with its version
    #[clap(arg_required_else_help = true, name = "pose-state")]
    PoseState {
        #[arg(help = "Container: ID or name (ex., base0, robot1/base0)")]
        identifier: String,
    },

    /// Show the 3D model info of a Container, or write the model file with -o
    #[clap(arg_required_else_help = true)]
    Model {
        #[arg(help = "Container: ID or name (ex., pantilt0, robot1/pantilt0)")]
        identifier: String,

        #[arg(long = "info", help = "Show the model info (default when -o is not given)")]
        info: bool,

        #[arg(
            short = 'o',
            long = "output",
            help = "Write the model file here. If it is a directory, the file name of the model is used"
        )]
        output: Option<String>,
    },

    /// Replace the 3D model of a running Container with a local file, or remove it with --clear (issue #389)
    #[clap(arg_required_else_help = true)]
    SetModel {
        #[arg(help = "Container: ID or name (ex., pantilt0, robot1/pantilt0)")]
        identifier: String,

        #[arg(help = "Model file to send (.glb / .gltf / .stl / .sdf). Its content is sent, not the path")]
        file: Option<String>,

        #[arg(long = "clear", help = "Remove the model of the Container", conflicts_with = "file")]
        clear: bool,

        #[arg(long = "format", help = "Format: glb, gltf, stl, sdf or other (default: from the extension)")]
        format: Option<String>,

        #[arg(long = "scale", help = "Meters per unit of the file (default: 1.0)")]
        scale: Option<f64>,

        #[arg(long = "up-axis", help = "Up axis in the file: y or z (default: y for glTF, z for others)")]
        up_axis: Option<String>,

        #[arg(long = "color", help = "Display color for formats without colors (#RRGGBB or #RRGGBBAA)")]
        color: Option<String>,
    },

    /// Destroy a container (CompositeContainer included)
    #[clap(arg_required_else_help = true)]
    Destroy {
        #[arg(help = "ID of container")]
        identifier: String,
    },
}

pub(crate) fn on_container(
    manifest: Value,
    working_dir: &Path,
    subcommand: ContSubCommands,
    args: Args,
) -> JuizResult<()> {
    let recursive = args.recursive;
    match subcommand {
        ContSubCommands::List {
            filepath,
            namespace,
            long,
        } => {
            log::trace!("container list command is selected.");
            let manifest2 = yaml_conf_load(filepath.clone())?;
            let rows = with_server_system(manifest2, working_dir, &args, |system| {
                container_list(system, recursive, namespace.as_deref(), long)
            })?;
            println!("{}", format_list(&rows, long));
        }
        ContSubCommands::Info { identifier } => {
            let profile = with_server_system(manifest, working_dir, &args, |system| {
                container_info(system, &identifier)
            })?;
            print!("{}", format_container_info(&profile));
        }
        ContSubCommands::Pose {
            identifier,
            reference,
            set,
        } => transformations::on_container_pose(manifest, working_dir, &args, &identifier, &reference, set)?,
        ContSubCommands::PoseState { identifier } => {
            transformations::on_container_pose_state(manifest, working_dir, &args, &identifier)?
        }
        ContSubCommands::Model {
            identifier,
            info,
            output,
        } => container_model::on_container_model(manifest, working_dir, &args, &identifier, info, output)?,
        ContSubCommands::SetModel {
            identifier,
            file,
            clear,
            format,
            scale,
            up_axis,
            color,
        } => container_model::on_container_set_model(
            manifest,
            working_dir,
            &args,
            &identifier,
            SetModelOptions {
                file,
                clear,
                format,
                scale,
                up_axis,
                color,
            },
        )?,
        ContSubCommands::Destroy { identifier } => {
            let id = with_server_system(manifest, working_dir, &args, |system| {
                container_destroy(system, &identifier)
            })?;
            println!("destroyed: {id}");
        }
    }
    Ok(())
}

/// Container の一覧。`long` なら CompositeContainer のスロットや Anchor の種類などを行の下に添える (issue #170)
fn container_list(
    system: &mut System,
    recursive: bool,
    namespace: Option<&str>,
    long: bool,
) -> JuizResult<Vec<ListRow>> {
    log::trace!("container_list() called");
    let ids = system.container_list(recursive)?;
    log::debug!("system.container_list() returns '{ids:?}'");
    let entries = ids.iter().map(ListEntry::from).collect();
    list_rows(entries, namespace, long, &|e| {
        match ContainerIdentifier::try_from(e.identifier.clone()) {
            Ok(id) => container_details(system, &id),
            Err(_) => Vec::new(),
        }
    })
}

/// Container の profile
fn container_info(system: &mut System, id: &str) -> JuizResult<ContainerProfile> {
    let c = system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .container(&id.to_owned().try_into()?)?;
    let profile = c.lock()?.profile()?;
    Ok(profile)
}

/// `info` の表示。profile と、その下に Composite の中身 (issue #170)
fn format_container_info(profile: &ContainerProfile) -> String {
    let mut s = format!("{profile}\n");
    s.push_str(&lines_text(slots_lines(profile).into_iter().map(|l| format!("  {l}"))));
    s
}

/// Container を消し、消した Container の ID を返す。ID の broker が指すサーバーで消す (issue #171)
fn container_destroy(system: &mut System, id: &str) -> JuizResult<String> {
    let cid: ContainerIdentifier = id.to_owned().try_into()?;
    let profile = if cid.broker_type_name == "core" {
        system.core_broker().lock_mut()?.container_destroy(&cid)?
    } else {
        let proxy = system.core_broker().lock_mut()?.worker_mut().broker_proxy(
            &cid.broker_type_name,
            &cid.broker_name,
            false,
        )?;
        let mut local = cid.clone();
        local.broker_type_name = "core".to_owned();
        local.broker_name = "core".to_owned();
        let p = juiz_write(&proxy)?.container_destroy(&local)?;
        p
    };
    Ok(profile.identifier().into())
}
