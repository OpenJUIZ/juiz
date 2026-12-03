//! juiz コマンドの本体。
//!
//! `juiz` コマンド(`src/bin/juiz/main.rs`)はここの [`main_with_args`] を呼ぶだけになっている。
//! Python から起動する `juiz`(pip で入る版、issue #88)も同じ関数を使い、
//! そのときは feature `python-entry` の [`python::main_with_args`] から GIL を解放して呼ぶ。

mod associate;
mod composite;
mod composition;
mod connection;
mod container;
mod container_process;
mod default_juiz_conf;
mod execution_context;
mod import;
mod launched;
mod model;
mod name;
mod namespace;
mod package;
mod process;
mod broker;
mod sdk;
mod setup;
mod transformations;
mod types;

#[cfg(feature = "python-entry")]
pub mod python;

use std::path::PathBuf;
use std::time::Duration;

use composite::{on_composite, CompositeSubCommands};
use connection::{on_connection, ConnectionSubCommands};
use container::{on_container, ContSubCommands};
use container_process::{on_container_process, ContProcSubCommands};
use execution_context::{on_execution_context, EcSubCommands};

use crate::process::{on_process, ProcSubCommands};
use crate::setup::{on_setup, SetupSubCommands};
use crate::transformations::{on_anchor, on_transform, AnchorSubCommands, TransformSubCommands};
use crate::types::{on_type, TypeSubCommands};
use juiz_core::prelude::*;
use juiz_core::utils::yaml_conf_load;
use juiz_core::log;
use std::ffi::OsString;

use clap::{Parser, Subcommand};

/// Simple program to greet a person
#[derive(Parser, Debug, Clone)]
#[command(author, version, about, long_about = None)]
#[clap(
    name = "juiz",
    author = "Yuki Suga",
    version = env!("CARGO_PKG_VERSION"),
    about = "JUIZ command-line tool"
)]
struct Args {
    /// Name of the person to greet
    #[arg(
        short = 'd',
        help = "Daemonize JUIZ server. The HTTP broker starts by default; use --no-http to suppress it."
    )]
    daemonize: bool,

    #[arg(
        short = 'w',
        default_value = "true",
        help = "Recursively walk subsystems."
    )]
    recursive: bool,

    #[arg(
        short = 'r',
        help = "Ratio of periodical execution. If this option is set, created object will periodically executed under the ratio you set [Hz]"
    )]
    ratio: Option<f64>,

    #[arg(
        long = "no-http",
        default_value = "false",
        help = "Do not start HTTP Broker. Used with -d or run. If you use this with --http option, http server will start."
    )]
    stop_http_broker: bool,

    #[arg(long = "http", help = "Start HTTP Broker. Default(false)")]
    start_http_broker: bool,

    #[arg(
        long = "no-port-fallback",
        help = "Stop when a broker's port is in use, instead of trying the next port (port_fallback: error for all brokers)."
    )]
    no_port_fallback: bool,

    #[arg(
        long = "no-adopt-master",
        help = "Do not take a juiz on a port in use as the mastersystem (adopt_master: false for all brokers)."
    )]
    no_adopt_master: bool,

    #[arg(
        short = 'f',
        default_value = "./juiz.conf",
        help = "Input system definition file path"
    )]
    filepath: String,

    #[arg(
        long = "ipc",
        help = "Start an IPC broker with this name (ex., cam0) for processes on the same machine. Clients connect with -s ipc://<name>."
    )]
    ipc: Option<String>,

    #[arg(
        long = "no-register",
        help = "Do not register this juiz in the name list of this machine (option.naming.register: false). Used with -d."
    )]
    no_register: bool,

    #[arg(
        long = "advertise",
        help = "Advertise this juiz on the LAN by mDNS so that other machines find it by name (option.naming.advertise: true). Needs a juiz built with the feature naming-mdns. The HTTP broker has no authentication, so use this only on a network you trust."
    )]
    advertise: bool,

    #[arg(
        long = "peer",
        value_name = "URL",
        help = "A juiz to ask for names when they are not found on this machine (ex., http://192.168.0.10:8000). Added to option.naming.peers. Can be written more than once. For networks where mDNS does not reach."
    )]
    peer: Vec<String>,

    #[arg(
        long = "otel",
        help = "Send traces to an OpenTelemetry collector by OTLP (option.telemetry.enable: true). Needs a juiz built with the feature otel. The endpoint is option.telemetry.endpoint, --otel-endpoint, OTEL_EXPORTER_OTLP_ENDPOINT or http://localhost:4317."
    )]
    otel: bool,

    #[arg(
        long = "otel-endpoint",
        value_name = "URL",
        help = "Where to send OpenTelemetry data by OTLP (ex., http://localhost:4317). Overrides option.telemetry.endpoint. Used with --otel or option.telemetry.enable: true."
    )]
    otel_endpoint: Option<String>,

    #[arg(
        long = "namespace",
        help = "Default namespace of the system. Overrides 'namespace' in the system definition file (ex., robot1). Use '/' for the root."
    )]
    namespace: Option<String>,

    #[arg(
        short = 's',
        long = "server",
        default_value = "http://127.0.0.1:8000",
        help = "Host of server (ex., http://localhost:8000). A registered name (ex., mobile_sim, robot1/mobile_sim, name://mobile_sim?type=http) is looked up in the name list of this machine"
    )]
    server: String,

    #[arg(
        short = 'C',
        long = "cwd",
        default_value = ".",
        help = "Set current working directory."
    )]
    cwd: String,

    #[arg(long = "process", help = "ProcessModule loader mode.")]
    process: Option<String>,

    #[arg(long = "container", help = "ContainerModule loader mode.")]
    container: Option<String>,

    #[arg(
        long = "container_process",
        help = "ContainerProcessModule loader mode."
    )]
    container_process: Option<String>,

    #[arg(long = "component", help = "ComponentModule loader mode.")]
    component: Option<String>,

    #[arg(short = 'l', help = "Module Language", default_value = "rust")]
    module_language: String,

    #[arg(
        short = '1',
        long = "c1",
        help = "Create one instance for every manually loaded module",
        default_value = "false"
    )]
    module_create: bool,

    #[arg(
        short = 'c',
        long = "create",
        value_delimiter = ',',
        help = "Pass typeName to create one instance for every manually loaded module"
    )]
    create_instance: Vec<String>,

    #[arg(
        short = 'e',
        help = "Execute manually loaded module once",
        default_value = "false"
    )]
    module_execute: bool,

    #[arg(
        long = "print",
        help = "print output of execute. Use -e option with this.",
        default_value = "false"
    )]
    module_execute_print: bool,

    #[arg(
        short = 'm',
        help = "Print manifest of loaded module",
        default_value = "false"
    )]
    module_manifest_print: bool,

    #[clap(subcommand)]
    subcommand: Option<SubCommands>,
}

#[derive(Debug, Subcommand, Clone)]
enum SubCommands {
    // Setup tools
    #[clap(arg_required_else_help = false)]
    Setup {
        #[clap(subcommand)]
        subcommand: SetupSubCommands,
    },

    // Process tools
    #[clap(arg_required_else_help = false)]
    Process {
        #[clap(subcommand)]
        subcommand: ProcSubCommands,
    },

    // Container tools
    #[clap(arg_required_else_help = false)]
    Container {
        #[clap(subcommand)]
        subcommand: ContSubCommands,
    },

    // Container tools
    #[clap(arg_required_else_help = false)]
    ContainerProcess {
        #[clap(subcommand)]
        subcommand: ContProcSubCommands,
    },

    // Execution Context tools
    #[clap(arg_required_else_help = false)]
    Ec {
        #[clap(subcommand)]
        subcommand: EcSubCommands,
    },

    // Connection tools
    #[clap(arg_required_else_help = false)]
    Connection {
        #[clap(subcommand)]
        subcommand: ConnectionSubCommands,
    },

    // Composite tools (issue #171)
    #[clap(arg_required_else_help = false)]
    Composite {
        #[clap(subcommand)]
        subcommand: CompositeSubCommands,
    },

    // Transform tools (Transformations、issue #370)
    #[clap(arg_required_else_help = false)]
    Transform {
        #[clap(subcommand)]
        subcommand: TransformSubCommands,
    },

    // Anchor tools (Transformations、issue #370)
    #[clap(arg_required_else_help = false)]
    Anchor {
        #[clap(subcommand)]
        subcommand: AnchorSubCommands,
    },

    // Type tools (issue #197)
    #[clap(arg_required_else_help = false)]
    Type {
        #[clap(subcommand)]
        subcommand: TypeSubCommands,
    },

    // Model tools (ContainerModel、issue #382)
    #[clap(arg_required_else_help = false)]
    Model {
        #[clap(subcommand)]
        subcommand: model::ModelSubCommands,
    },

    /// Import a URDF / SDF robot as a conf (Containers, Transforms and models, issue #388)
    #[clap(arg_required_else_help = true)]
    Import {
        #[clap(subcommand)]
        subcommand: import::ImportSubCommands,
    },

    /// OPM models of juiz systems: juiz-OPL, checks, diagrams and OPX (the same as juiz_opm)
    ///
    /// `juiz opl --help` lists the commands. See https://github.com/OpenJUIZ/juiz_opm.
    #[clap(disable_help_flag = true)]
    Opl {
        /// the arguments of juiz_opm (from-conf, check, draw, opx, ...)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },

    /// Generate schemas and code from juiz IDL (.jidl) files (same as juiz-idl, issue #191)
    Idl {
        #[command(flatten)]
        args: juiz_idl::cli::IdlArgs,
    },

    /// Create a new package skeleton, and more (same as juiz-pkg, docs/spec/pkg.md)
    Pkg {
        #[command(flatten)]
        args: juiz_pkg::cli::PkgArgs,
    },

    /// List the juiz running on this machine, and find one by its name (docs/spec/naming.md §9.3)
    #[clap(arg_required_else_help = true)]
    Name {
        #[clap(subcommand)]
        subcommand: name::NameSubCommands,
    },

    /// Install broker plugins (C ABI) such as zenoh, and list the broker types (docs/spec/broker-plugin-abi.md §10)
    #[clap(arg_required_else_help = true)]
    Broker {
        #[clap(subcommand)]
        subcommand: broker::BrokerSubCommands,
    },

    /// Install libjuiz_sdk for C++ / Haskell plugins, and show where it is (issue #548)
    #[clap(arg_required_else_help = true)]
    Sdk {
        #[clap(subcommand)]
        subcommand: sdk::SdkSubCommands,
    },

    /// Pack a directory with juizapp.yaml into a .juizapp package (docs/spec/app-package.md §6)
    Pack {
        /// Directory that has juizapp.yaml
        dir: String,

        /// Output file or directory (default: <name>-<version>.juizapp in the current directory)
        #[arg(short = 'o', long = "output")]
        output: Option<String>,

        /// Put only the plugins of this target (ex., x86_64-unknown-linux-gnu). Can be repeated.
        #[arg(long = "target")]
        target: Vec<String>,
    },

    /// Check, extract and run a .juizapp package or an installed package (docs/spec/app-package.md §7)
    Run {
        /// .juizapp file, or the name of an installed package (name or name@version)
        package: String,

        /// conf in the package to start with (default: 'entry' in juizapp.yaml)
        #[arg(long = "entry")]
        entry: Option<String>,

        #[arg(long = "http", help = "Start HTTP Broker even if option.http_broker.start is false in the conf.")]
        start_http_broker: bool,

        #[arg(
            long = "no-http",
            help = "Do not start HTTP Broker even if the conf has no option.http_broker or says start: true. --http wins."
        )]
        stop_http_broker: bool,

        #[arg(long = "no-port-fallback", help = "Stop when a broker's port is in use (same as juiz --no-port-fallback).")]
        no_port_fallback: bool,

        #[arg(long = "no-adopt-master", help = "Do not take a juiz on a port in use as the mastersystem (same as juiz --no-adopt-master).")]
        no_adopt_master: bool,

        #[arg(long = "ipc", help = "Start an IPC broker with this name (same as juiz --ipc).")]
        ipc: Option<String>,

        #[arg(long = "namespace", help = "Default namespace of the system (same as juiz --namespace).")]
        namespace: Option<String>,

        /// Where to connect a dependency: <name>=<URL> (ex., robot_base=ipc://robot_base2), or <name>=none not to connect it. Can be repeated.
        #[arg(long = "depend")]
        depend: Vec<String>,

        /// Rename a topic that processes in the conf subscribe or publish: <old>=<new> (ex., cmd_vel=cmd_vel_dwa). Can be repeated.
        #[arg(long = "remap")]
        remap: Vec<String>,

        /// Port of the HTTP broker (overrides option.http_broker.port in the conf). Does not change whether it starts.
        #[arg(long = "http-port")]
        http_port: Option<u16>,

        /// Do not ask; take the recommended choice when a port is in use.
        #[arg(short = 'y', long = "yes")]
        yes: bool,

        /// Do not ask; behave as when not run from a terminal. Wins over --yes.
        #[arg(long = "no-prompt")]
        no_prompt: bool,

        /// Forget where the dependencies of this app were found last time (the remembered connections).
        #[arg(long = "forget-depends")]
        forget_depends: bool,

        /// Do not register this juiz in the name list of this machine (option.naming.register: false).
        #[arg(long = "no-register")]
        no_register: bool,

        /// Advertise this juiz on the LAN by mDNS (option.naming.advertise: true). Needs the feature naming-mdns.
        #[arg(long = "advertise")]
        advertise: bool,

        /// A juiz to ask for the dependencies and names (ex., http://192.168.0.10:8000). Added to option.naming.peers. Can be written more than once.
        #[arg(long = "peer", value_name = "URL")]
        peer: Vec<String>,

        /// Send traces to an OpenTelemetry collector by OTLP (option.telemetry.enable: true). Needs the feature otel.
        #[arg(long = "otel")]
        otel: bool,

        /// Where to send OpenTelemetry data by OTLP (ex., http://localhost:4317). Overrides option.telemetry.endpoint.
        #[arg(long = "otel-endpoint", value_name = "URL")]
        otel_endpoint: Option<String>,

        /// Started from the file association or another window (not for users to type).
        #[arg(long = "launched", hide = true)]
        launched: bool,
    },

    /// Install a .juizapp package (docs/spec/app-package.md §8)
    Install {
        /// .juizapp file
        package: String,

        /// Started from the file association (not for users to type).
        #[arg(long = "launched", hide = true)]
        launched: bool,
    },

    /// Remove an installed package: name (all versions) or name@version
    Uninstall {
        package: String,
    },

    /// List installed packages
    Packages {},

    /// Run .juizapp files with this juiz on double-click (this user only; Windows, macOS, Linux). docs/spec/app-package.md §17
    Associate {
        /// Remove the association instead
        #[arg(long = "remove")]
        remove: bool,
    },
}

fn do_task_once(system: &mut System, args: Args) -> JuizResult<()> {
    // println!("System started once");
    let language = args.module_language;
    let create_every = args.module_create;
    let ratio = args.ratio;
    let execute = if ratio.is_some() {
        true
    } else {
        args.module_execute
    };
    let print = args.module_execute_print;
    let module_manifest_print = args.module_manifest_print;
    let create_instance = args.create_instance;
    if let Some(process_path) = args.process {
        let pm: ProcessManifest = serde_json::from_value(
            system
                .core_broker()
                .lock_mut()?
                .system_load_process(language, process_path)?,
        )?;
        if module_manifest_print {
            println!("{pm:?}");
        }
        if create_every {
            let process_proxy = create_process_by_pm(system, &pm)?;
            if execute {
                let v = process_proxy.lock_mut()?.execute()?;
                if print {
                    println!("{v:?}");
                }
            }
        } else {
            for create_type_name in create_instance.iter() {
                if pm.type_name == create_type_name.as_str() {
                    let process_proxy = create_process_by_pm(system, &pm)?;
                    if execute {
                        let v = process_proxy.lock_mut()?.execute()?;
                        if print {
                            println!("{v:?}");
                        }
                    }
                }
            }
        }
    } else if let Some(container_path) = args.container {
        let cm: ContainerManifest = serde_json::from_value(
            system
                .core_broker()
                .lock_mut()?
                .system_load_container(language.clone(), container_path)?,
        )?;
        let mut container_id = None;
        if module_manifest_print {
            println!("{cm:?}");
        }
        if create_every {
            let container_ptr = create_container_by_cm(system, &cm)?;
            container_id = Some(container_ptr.identifier().clone());
        } else {
            for create_type_name in create_instance.iter() {
                if cm.type_name == create_type_name.as_str() {
                    let container_ptr = create_container_by_cm(system, &cm)?;
                    container_id = Some(container_ptr.identifier().clone());
                    break;
                }
            }
        }
        if let Some(container_process_path) = args.container_process {
            let pm: ProcessManifest = serde_json::from_value(
                system
                    .core_broker()
                    .lock_mut()?
                    .system_load_container_process(language, container_process_path)?,
            )?;
            if module_manifest_print {
                println!("{pm:?}");
            }
            if create_every {
                let process_proxy =
                    create_container_process_by_cid_and_pm(system, &container_id.unwrap(), &pm)?;
                if execute {
                    let v = process_proxy.lock_mut()?.execute()?;
                    if print {
                        println!("{v:?}");
                    }
                }
            } else {
                if let Some(cid) = container_id {
                    for create_type_name in create_instance.iter() {
                        if pm.type_name == create_type_name.as_str() {
                            let process_proxy =
                                create_container_process_by_cid_and_pm(system, &cid, &pm)?;
                            if execute {
                                let v = process_proxy.lock_mut()?.execute()?;
                                if print {
                                    println!("{v:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    } else if let Some(component_path) = args.component {
        let compm: ComponentManifest = system
            .core_broker()
            .lock_mut()?
            .system_load_component(language, component_path)?
            .try_into()?;
        if module_manifest_print {
            println!("{compm:}");
        }
        for pm in compm.processes.iter() {
            let proc = create_process_by_pm(system, pm)?;
            if execute {
                let v = proc.lock_mut()?.execute()?;
                if print {
                    println!("{v:?}");
                }
            }
        }
        for cm in compm.containers.iter() {
            let cont = create_container_by_cm(system, cm)?;
            let cid = cont.identifier().clone();
            for pm in cm.processes.iter() {
                let cproc = create_container_process_by_cid_and_pm(system, &cid, pm)?;
                if execute {
                    let v = cproc.lock_mut()?.execute()?;
                    if print {
                        println!("{v:?}");
                    }
                }
            }
        }
    }
    Ok(())
}

fn do_task(system: &mut System, args: Args) -> JuizResult<()> {
    // println!("System started");
    let language = args.module_language;
    let create = args.module_create;
    let ratio = args.ratio;
    let execute = if ratio.is_some() {
        true
    } else {
        args.module_execute
    };
    let print = args.module_execute_print;
    let module_manifest_print = args.module_manifest_print;
    if let Some(process_path) = args.process {
        let pm: ProcessManifest = serde_json::from_value(
            system
                .core_broker()
                .lock_mut()?
                .system_load_process(language, process_path)?,
        )?;
        if module_manifest_print {
            println!("{pm:?}");
        }
        if create {
            let type_name = pm.type_name;
            let prof = system.core_broker().lock_mut()?.process_create(
                &ProcessManifest::new(type_name.as_str()).name(format!("{}0", type_name).as_str()),
            )?;
            if execute {
                let identifier = prof.identifier();
                //let identifier = obj_get_str(&prof, "identifier")?;
                let process_proxy = system
                    .core_broker()
                    .lock()?
                    .worker()
                    .process_from_identifier(&identifier, true)?;
                if let Some(ratio_hz) = ratio {
                    let duration = Duration::from_secs_f64(1.0 / ratio_hz);
                    loop {
                        // let ratio_sec = (1.0 / ratio_hz).floor() as u64;
                        // let ratio_nanosec = ((1.0 / ratio_hz).fract() * 1000000000) as u64;

                        std::thread::sleep(duration);
                        let v = process_proxy.lock_mut()?.execute()?;
                        if print {
                            println!("{v:?}");
                        }
                    }
                } else {
                    let v = process_proxy.lock_mut()?.execute()?;
                    if print {
                        println!("{v:?}");
                    }
                }
            }
        }
    } else if let Some(container_path) = args.container {
        let cm: ContainerManifest = serde_json::from_value(
            system
                .core_broker()
                .lock_mut()?
                .system_load_container(language.clone(), container_path)?,
        )?;
        let mut container_id = None;
        if module_manifest_print {
            println!("{cm:?}");
        }
        if create {
            let type_name = cm.type_name.clone();
            let name = format!("{}0", type_name);
            //let  mut cp = CapsuleMap::new();
            //cp.insert("name".to_owned(), jvalue!(name).into());
            //cp.insert("type_name".to_owned(), jvalue!(type_name).into());
            let cm2 = cm.clone().name(name.as_str());
            let cont_prof = system
                .core_broker()
                .lock_mut()?
                .container_create(&cm2, CapsuleMap::new())?;
            //container_id = Some(obj_get_str(&cont_prof, "identifier")?.to_owned());
            container_id = Some(cont_prof.identifier());
        }
        if let Some(container_process_path) = args.container_process {
            let pm: ProcessManifest = serde_json::from_value(
                system
                    .core_broker()
                    .lock_mut()?
                    .system_load_container_process(language, container_process_path)?,
            )?;
            if module_manifest_print {
                println!("{pm:?}");
            }
            if create {
                let type_name = pm.type_name;
                let prof = system.core_broker().lock_mut()?.container_process_create(
                    &container_id.unwrap(),
                    &ProcessManifest::new(type_name.as_str())
                        .name(format!("{}0", type_name).as_str()),
                )?;
                if execute {
                    // let identifier = obj_get_str(&prof, "identifier")?;
                    let identifier = prof.identifier();
                    let process_proxy = system
                        .core_broker()
                        .lock()?
                        .worker()
                        .any_process_from_identifier(&identifier, true)?;
                    if let Some(ratio_hz) = ratio {
                        let duration = Duration::from_secs_f64(1.0 / ratio_hz);
                        loop {
                            std::thread::sleep(duration);
                            let v = process_proxy.lock_mut()?.execute()?;
                            if print {
                                println!("{v:?}");
                            }
                        }
                    } else {
                        let v = process_proxy.lock_mut()?.execute()?;
                        if print {
                            println!("{v:?}");
                        }
                    }
                }
            }
        }
    } else if let Some(component_path) = args.component {
        let compm: ComponentManifest = system
            .core_broker()
            .lock_mut()?
            .system_load_component(language, component_path)?
            .try_into()?;
        if module_manifest_print {
            println!("{compm:}");
        }
        // 作るのは最初の 1 回だけ。-r のときは作ったものを周期で実行する
        // (毎周期作ると 2 周目に同じ名前の二重登録でエラーになっていた)
        let mut procs: Vec<ProcessPtr> = Vec::new();
        if create {
            for pm in compm.processes.iter() {
                procs.push(create_process_by_pm(system, pm)?);
            }
            for cm in compm.containers.iter() {
                let cont = create_container_by_cm(system, cm)?;
                let cid = cont.identifier().clone();
                for pm in cm.processes.iter() {
                    procs.push(create_container_process_by_cid_and_pm(system, &cid, pm)?);
                }
            }
        }
        loop {
            if execute {
                for p in procs.iter() {
                    let v = p.lock_mut()?.execute()?;
                    if print {
                        println!("{v:?}");
                    }
                }
            }
            match ratio {
                Some(ratio_hz) => std::thread::sleep(Duration::from_secs_f64(1.0 / ratio_hz)),
                None => break,
            }
        }
    }
    Ok(())
}

fn create_process_by_pm(system: &mut System, pm: &ProcessManifest) -> JuizResult<ProcessPtr> {
    let type_name = pm.type_name.clone();
    let prof = system.core_broker().lock_mut()?.process_create(
        &ProcessManifest::new(type_name.as_str()).name(format!("{}0", type_name).as_str()),
    )?;
    //let pid = Some(obj_get_str(&prof, "identifier")?.to_owned());
    let pid = Some(prof.identifier());
    system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .process_from_identifier(&pid.unwrap(), true)
}

fn create_container_by_cm(system: &mut System, cm: &ContainerManifest) -> JuizResult<ContainerPtr> {
    //let type_name = cm.type_name.clone();
    let name = format!("{}0", cm.type_name);
    let cm2 = cm.clone().name(name.as_str());
    let cp = CapsuleMap::new();
    // cp.insert("name".to_owned(), jvalue!(name).into());
    // cp.insert("type_name".to_owned(), jvalue!(type_name).into());

    let cont_prof = system
        .core_broker()
        .lock_mut()?
        .container_create(&cm2, cp)?;
    // let container_id = Some(obj_get_str(&cont_prof, "identifier")?.to_owned());
    let container_id = Some(cont_prof.identifier());
    system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .container_from_identifier(&container_id.unwrap())
}

fn create_container_process_by_cid_and_pm(
    system: &mut System,
    cid: &ContainerIdentifier,
    pm: &ProcessManifest,
) -> JuizResult<ProcessPtr> {
    let type_name = pm.type_name.clone();
    let prof = system.core_broker().lock_mut()?.container_process_create(
        &cid,
        &ProcessManifest::new(type_name.as_str()).name(format!("{}0", type_name).as_str()),
    )?;
    // let pid = Some(obj_get_str(&prof, "identifier")?.to_owned());
    let pid = prof.identifier();
    system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .any_process_from_identifier(&pid, true)
}

/// コマンドライン引数(先頭はプログラム名)を受け取って juiz を実行し、終了コードを返す。
///
/// 引数の誤りや `--help` は clap のメッセージを表示して、それに応じた終了コードを返す。
/// プロセスは終了させないので、Python から呼んだときも呼び出し元に戻る。
pub fn main_with_args<I, T>(args: I) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    // env_logger に加えて、option.telemetry.logs: true のときは OpenTelemetry にも流す (docs/spec/telemetry.md §9)
    let _ = juiz_core::telemetry::init_logger();
    let args = match Args::try_parse_from(args) {
        Ok(args) => args,
        Err(e) => {
            let _ = e.print();
            return e.exit_code();
        }
    };
    // juiz opl は系を作らないので、設定ファイルを読まずに juiz_opm と同じように動かす (juiz_opm の 0021)
    if let Some(SubCommands::Opl { args: opl }) = &args.subcommand {
        return opl_exit_code(juiz_opm::cli::run("juiz opl", opl.clone()));
    }
    // juiz idl は系を作らないので、設定ファイルを読まずに juiz-idl と同じように動かす
    if let Some(SubCommands::Idl { args: idl }) = &args.subcommand {
        // export-ros2 は .juizapp も読む。--from-system は系を作って型の登録所を読む (下の run で)
        if let Some(juiz_idl::cli::IdlCommand::ExportRos2(export)) = &idl.command {
            if !export.from_system {
                return match types::run_export_ros2_files(export) {
                    Ok(_) => 0,
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                };
            }
        }
    }
    if let Some(SubCommands::Idl { args }) = args
        .subcommand
        .as_ref()
        .filter(|c| !is_export_ros2_from_system(c))
    {
        return match juiz_idl::cli::run(args) {
            Ok(_) => 0,
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        };
    }
    // juiz import も系を作らない (docs/spec/container-model.md §13.1)
    if let Some(SubCommands::Import { subcommand }) = &args.subcommand {
        return import::run_import_command(subcommand);
    }
    // juiz model check も系を作らない (docs/spec/container-model.md §9.2)
    if let Some(SubCommands::Model { subcommand }) = &args.subcommand {
        return model::run_model_command(subcommand);
    }
    // juiz name も系を作らない (docs/spec/naming.md §9.3)
    if let Some(SubCommands::Name { subcommand }) = &args.subcommand {
        return name::run_name_command(subcommand, &args.peer);
    }
    // juiz broker も系を作らない (docs/spec/broker-plugin-abi.md §10.4、#638)
    if let Some(SubCommands::Broker { subcommand }) = &args.subcommand {
        return broker::run_broker_command(subcommand);
    }
    // juiz sdk も系を作らない (issue #548)
    if let Some(SubCommands::Sdk { subcommand }) = &args.subcommand {
        return sdk::run_sdk_command(subcommand);
    }
    // juiz pkg も系を作らない (docs/spec/pkg.md §2.1)
    if let Some(SubCommands::Pkg { args }) = &args.subcommand {
        // design check --plugin・design --from-plugin のプラグインは juiz_core で開く (docs/spec/design.md §8.5・§8.6)
        let loader = |path: &std::path::Path, lang: juiz_pkg::Lang| {
            juiz_core::load_component_manifest_file(path, lang.plugin_language()).map_err(|e| format!("{e:#}"))
        };
        return match juiz_pkg::cli::run_with(args, &loader) {
            Ok(_) => 0,
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        };
    }
    // juiz pack / juiz run も系の conf (-f) を読まない
    let launched = launched_flag(&args);
    match package_command(&args) {
        Some(Ok(_)) => {
            // ダブルクリックのインストールは終わるとすぐ窓が消えるので、結果を読めるように待つ (§17.3)
            if matches!(args.subcommand, Some(SubCommands::Install { launched: true, .. })) {
                launched::wait_for_enter();
            }
            return 0;
        }
        // 利用者がやめるを選んだときは何も出さない (docs/spec/app-package.md §15.1)
        Some(Err(e)) if e.downcast_ref::<package::precheck::Quit>().is_some() => return 1,
        Some(Err(e)) => {
            eprintln!("error: {e:#}");
            // 関連付けから起動したときは、エラーの文が窓ごと消えないように待つ (§17.3)
            if launched {
                launched::wait_for_enter();
            }
            return 1;
        }
        None => {}
    }
    match run(args) {
        Ok(_) => 0,
        Err(e) => {
            println!("Error:{:?}", e);
            1
        }
    }
}

/// `--launched`(関連付けや別窓から起動された、§17.3)が付いているか
fn launched_flag(args: &Args) -> bool {
    matches!(
        args.subcommand,
        Some(SubCommands::Run { launched: true, .. }) | Some(SubCommands::Install { launched: true, .. })
    )
}

/// `juiz pack`・`juiz run`・`juiz install` などパッケージのコマンドを実行する。どれでもなければ None
fn package_command(args: &Args) -> Option<JuizResult<()>> {
    match args.subcommand.as_ref()? {
        SubCommands::Pack { dir, output, target } => Some(
            package::pack::pack(&package::pack::PackOptions {
                dir: PathBuf::from(dir),
                output: output.as_ref().map(PathBuf::from),
                targets: target.clone(),
            })
            .map(|p| {
                let m = &p.manifest;
                println!(
                    "Packed {} {} ({}; {} files) into {}",
                    m.name,
                    m.version,
                    m.targets.as_deref().unwrap_or_default().join(", "),
                    m.files.as_ref().map(|f| f.len()).unwrap_or(0),
                    p.path.display()
                );
            }),
        ),
        SubCommands::Run {
            package,
            entry,
            start_http_broker,
            stop_http_broker,
            no_port_fallback,
            no_adopt_master,
            ipc,
            namespace,
            depend,
            remap,
            http_port,
            yes,
            no_prompt,
            forget_depends,
            no_register,
            advertise,
            peer,
            otel,
            otel_endpoint,
            launched,
        } => Some(package::run::run_package(&package::run::RunOptions {
            package: package.clone(),
            entry: entry.clone(),
            start_http_broker: *start_http_broker || args.start_http_broker,
            stop_http_broker: *stop_http_broker || args.stop_http_broker,
            no_port_fallback: *no_port_fallback || args.no_port_fallback,
            no_adopt_master: *no_adopt_master || args.no_adopt_master,
            ipc: ipc.clone().or_else(|| args.ipc.clone()),
            namespace: namespace.clone().or_else(|| args.namespace.clone()),
            depends: depend.clone(),
            remaps: remap.clone(),
            http_port: *http_port,
            yes: *yes,
            no_prompt: *no_prompt,
            forget_depends: *forget_depends,
            no_register: *no_register || args.no_register,
            advertise: *advertise || args.advertise,
            peers: args.peer.iter().chain(peer.iter()).cloned().collect(),
            otel: *otel || args.otel,
            otel_endpoint: otel_endpoint.clone().or_else(|| args.otel_endpoint.clone()),
            launched: *launched,
        })),
        SubCommands::Install { package, launched } => Some((|| {
            use package::install::{install, InstallOutcome};
            if *launched {
                // 窓のタイトルは読めたら付ける。読めないときのエラーは install が出す
                if let Ok((_, m)) = package::run::open_package(std::path::Path::new(package)) {
                    launched::set_title(&launched::title(&m.name, &m.version.to_string()));
                }
            }
            let data = package::install::data_dir()?;
            match install(std::path::Path::new(package), &data, &package::run::Host::current())? {
                InstallOutcome::Installed(i) => println!(
                    "Installed {} {} into {}",
                    i.manifest.name,
                    i.manifest.version,
                    i.dir.display()
                ),
                InstallOutcome::AlreadyInstalled(i) => println!(
                    "{} {} is already installed in {}",
                    i.manifest.name,
                    i.manifest.version,
                    i.dir.display()
                ),
            }
            Ok(())
        })()),
        SubCommands::Uninstall { package } => Some((|| {
            let data = package::install::data_dir()?;
            for i in package::install::uninstall(package, &data)? {
                println!("Uninstalled {} {}", i.manifest.name, i.manifest.version);
            }
            Ok(())
        })()),
        SubCommands::Associate { remove } => Some(associate::run(*remove)),
        SubCommands::Packages {} => Some((|| {
            let data = package::install::data_dir()?;
            let all = package::install::list(&data)?;
            if all.is_empty() {
                println!(
                    "No packages are installed in {}",
                    data.join("packages").display()
                );
            } else {
                print!("{}", package::install::format_table(&all));
            }
            Ok(())
        })()),
        _ => None,
    }
}

/// --ipc <name> で、conf の brokers に IPC ブローカーを足す (docs/spec/ipc-broker.md §4.2)
fn add_ipc_broker(mut manifest: Value, ipc: Option<&str>) -> JuizResult<Value> {
    let Some(name) = ipc else {
        return Ok(manifest);
    };
    let obj = manifest
        .as_object_mut()
        .ok_or_else(|| juiz_core::anyhow::anyhow!("the system definition file must be a map"))?;
    let brokers = obj.entry("brokers").or_insert_with(|| jvalue!([]));
    if brokers.is_null() {
        *brokers = jvalue!([]);
    }
    brokers
        .as_array_mut()
        .ok_or_else(|| juiz_core::anyhow::anyhow!("'brokers' in the system definition file must be a list"))?
        .push(jvalue!({ "type_name": "ipc", "name": name }));
    Ok(manifest)
}

/// juiz_opm の終了の状態 (0 は問題なし、1 は誤りあり、2 は使い方か読み書きの誤り) を数にする
fn opl_exit_code(code: std::process::ExitCode) -> i32 {
    if code == std::process::ExitCode::SUCCESS {
        0
    } else if code == std::process::ExitCode::from(1) {
        1
    } else {
        2
    }
}

/// `juiz idl export-ros2 --from-system` と `juiz idl import-ros2 --from-system` (系を作る、ほかの juiz idl は作らない)
fn is_export_ros2_from_system(c: &SubCommands) -> bool {
    match c {
        SubCommands::Idl {
            args: juiz_idl::cli::IdlArgs { command: Some(juiz_idl::cli::IdlCommand::ExportRos2(e)), .. },
        } => e.from_system,
        SubCommands::Idl {
            args: juiz_idl::cli::IdlArgs { command: Some(juiz_idl::cli::IdlCommand::ImportRos2(i)), .. },
        } => i.from_system,
        _ => false,
    }
}

fn run(mut args: Args) -> JuizResult<()> {
    log::trace!("【呼出】juiz_app::run called");
    // -s に名前を書いたら、この機械の登録で引いた URL にする (docs/spec/naming.md §9.2)
    if args.subcommand.is_some() {
        if let Some(url) = name::resolve_server(&args.server, &args.peer)? {
            args.server = url;
        }
    }
    let mut manifest = namespace::override_namespace(
        yaml_conf_load(args.filepath.clone())?,
        args.namespace.as_deref(),
    )?;
    // profile の package は juiz run でパッケージから起動したときだけ載せる (docs/spec/app-package.md §10.1)
    if let Some(obj) = manifest.as_object_mut() {
        obj.remove("package");
    }
    let mut manifest = add_ipc_broker(manifest, args.ipc.as_deref())?;
    if args.no_register {
        juiz_core::naming::set_register_option(&mut manifest, false);
    }
    if args.advertise {
        juiz_core::naming::set_advertise_option(&mut manifest, true);
    }
    juiz_core::naming::peers::add_peers_option(&mut manifest, &args.peer);
    apply_otel_args(&mut manifest, args.otel, args.otel_endpoint.as_deref())?;
    // ポートが使用中のときの扱い (docs/spec/app-package.md §16.2)
    juiz_core::port_policy::override_port_policy(
        &mut manifest,
        args.no_port_fallback,
        args.no_adopt_master,
    );
    // -d は HTTP ブローカーを立てる。--no-http で立てない。--http はどちらでも立てる (issue #306)
    let flag_start = args.start_http_broker || (args.daemonize && !args.stop_http_broker);
    let manifest_filepath = PathBuf::from(args.filepath.as_str().to_string());
    let working_dir = manifest_filepath.parent().unwrap();
    let ratio = args.ratio;
    // サブコマンドが指定されていない場合は単純に起動。
    if args.subcommand.is_none() {
        //let daemonize = ratio.is_some() || args.daemonize;
        if args.daemonize || ratio.is_some() {
            return System::new(manifest)?
                .set_working_dir(working_dir)
                .set_naming_probe(Box::new(name::AppProbe), name::app_kinds())
                .start_http_broker(flag_start)
                .setup()?
                //.add_subsystem_by_id(Some(server))?
                .run_and_do(|system| do_task(system, args));
        } else {
            return System::new(manifest)?
                .set_working_dir(working_dir)
                .start_http_broker(flag_start)
                .setup()?
                //.add_subsystem_by_id(Some(server))?
                .run_and_do_once(|system| do_task_once(system, args));
        }
    }
    // サブコマンドがある場合
    let command = args.clone().subcommand.unwrap();
    match command {
        SubCommands::Setup { subcommand } => on_setup(manifest, subcommand, args),
        SubCommands::Process { subcommand } => on_process(manifest, working_dir, subcommand, args),
        SubCommands::Container { subcommand } => {
            on_container(manifest, working_dir, subcommand, args)
        }
        SubCommands::ContainerProcess { subcommand } => {
            on_container_process(manifest, working_dir, subcommand, args)
        }
        SubCommands::Ec { subcommand } => {
            on_execution_context(manifest, working_dir, subcommand, args)
        }
        SubCommands::Connection { subcommand } => {
            on_connection(manifest, working_dir, subcommand, args)
        }
        SubCommands::Composite { subcommand } => {
            on_composite(manifest, working_dir, subcommand, args)
        }
        SubCommands::Type { subcommand } => on_type(manifest, working_dir, subcommand, args),
        SubCommands::Idl {
            args:
                juiz_idl::cli::IdlArgs {
                    command: Some(juiz_idl::cli::IdlCommand::ExportRos2(export)),
                    ..
                },
        } if export.from_system => {
            types::on_export_ros2_from_system(manifest, working_dir, export, args)
        }
        SubCommands::Idl {
            args:
                juiz_idl::cli::IdlArgs {
                    command: Some(juiz_idl::cli::IdlCommand::ImportRos2(import)),
                    ..
                },
        } if import.from_system => {
            types::on_import_ros2_from_system(manifest, working_dir, import, args)
        }
        SubCommands::Transform { subcommand } => {
            on_transform(manifest, working_dir, subcommand, args)
        }
        SubCommands::Anchor { subcommand } => on_anchor(manifest, working_dir, subcommand, args),
        SubCommands::Idl { .. }
        | SubCommands::Opl { .. }
        | SubCommands::Model { .. }
        | SubCommands::Import { .. }
        | SubCommands::Pkg { .. }
        | SubCommands::Sdk { .. }
        | SubCommands::Broker { .. }
        | SubCommands::Name { .. }
        | SubCommands::Pack { .. }
        | SubCommands::Run { .. }
        | SubCommands::Install { .. }
        | SubCommands::Uninstall { .. }
        | SubCommands::Packages { .. }
        | SubCommands::Associate { .. } => {
            unreachable!()
        }
        /* _ => {
            return Ok(())
        } */
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// juiz pkg target が conf の {target} の置き換え先と同じ名前を出す (docs/spec/pkg.md §2.3)
    #[test]
    fn pkg_target_is_host_target() {
        assert_eq!(juiz_pkg::HOST_TARGET, juiz_core::HOST_TARGET);
        assert_eq!(juiz_pkg::JUIZ_VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn add_ipc_broker_appends_to_brokers() {
        // --ipc が無ければそのまま
        let m = jvalue!({ "name": "a" });
        assert_eq!(add_ipc_broker(m.clone(), None).unwrap(), m);
        // brokers が無い / null / ある
        for m in [
            jvalue!({ "name": "a" }),
            jvalue!({ "name": "a", "brokers": null }),
        ] {
            let m = add_ipc_broker(m, Some("cam0")).unwrap();
            assert_eq!(m["brokers"], jvalue!([{ "type_name": "ipc", "name": "cam0" }]));
        }
        let m = add_ipc_broker(
            jvalue!({ "brokers": [{ "type_name": "qmp", "name": "q" }] }),
            Some("cam0"),
        )
        .unwrap();
        assert_eq!(m["brokers"].as_array().unwrap().len(), 2);
        assert_eq!(m["brokers"][1]["type_name"], "ipc");
    }

    #[test]
    fn add_ipc_broker_rejects_invalid_conf() {
        assert!(add_ipc_broker(jvalue!([]), Some("cam0")).is_err());
        assert!(add_ipc_broker(jvalue!({ "brokers": "x" }), Some("cam0")).is_err());
    }
}

/// `--otel`・`--otel-endpoint` を conf の `option.telemetry` に書く (docs/spec/telemetry.md §4.2)。引数は conf より優先する
pub(crate) fn apply_otel_args(
    manifest: &mut juiz_core::prelude::Value,
    otel: bool,
    endpoint: Option<&str>,
) -> juiz_core::prelude::JuizResult<()> {
    if otel {
        juiz_core::telemetry::set_enable_option(manifest, true);
    }
    if let Some(e) = endpoint {
        juiz_core::telemetry::check_endpoint(e)
            .map_err(|err| juiz_core::anyhow::anyhow!("--otel-endpoint {e}: {err}"))?;
        juiz_core::telemetry::set_endpoint_option(manifest, e);
    }
    Ok(())
}
