//! `juiz connection` (接続の作成・削除・一覧)
//
// juiz connect http://localhost:8001/rust_talker0 http://localhost:8000/rust_listener0/arg1 --type push

use clap::Subcommand;
use std::path::Path;

use juiz_core::log;
use juiz_core::prelude::*;
use juiz_sdk::identifier::ConnectionIdentifier;

use super::{lines_text, server_proxy, with_server_system, with_system};
use crate::Args;

#[derive(Debug, Subcommand, Clone)]
pub(crate) enum ConnectionSubCommands {
    #[clap(arg_required_else_help = false)]
    Create {
        #[arg(
            long = "type",
            short = 't',
            help = "Type of connection: push, pull or apply. Default is push",
            default_value = "push"
        )]
        connection_type: String,

        #[arg(help = "ID of source process")]
        source: String,

        #[arg(help = "Inlet name of destination process")]
        arg_name: String,

        #[arg(help = "ID of destination process")]
        destination: String,

        #[arg(
            long = "case",
            help = "Pass only results of this branch (full name of a record in the source's union output)"
        )]
        case: Option<String>,
    },

    /// Delete a connection by an ID from `connection list`, or by <src> <arg> <dst> as in create
    #[clap(arg_required_else_help = true)]
    Delete {
        #[arg(
            num_args = 1..=3,
            help = "ID of connection (connection://<src>|<arg>|<dst>), or <src> <arg> <dst> as in create"
        )]
        connection: Vec<String>,
    },

    /// List connections. IDs are printed as a JSON array and can be passed to delete
    #[clap(arg_required_else_help = false)]
    List {
        #[arg(
            long = "long",
            help = "Show source, arg and destination of each connection"
        )]
        long: bool,
    },
}

pub(crate) fn on_connection(
    manifest: Value,
    working_dir: &Path,
    subcommand: ConnectionSubCommands,
    args: Args,
) -> JuizResult<()> {
    let server = args.server.clone();
    match subcommand {
        ConnectionSubCommands::Create {
            connection_type,
            source,
            arg_name,
            destination,
            case,
        } => {
            log::trace!("connection connect command is selected. args={args:?}");
            with_server_system(manifest, working_dir, &args, |system| {
                connection_create(system, source, arg_name, destination, connection_type, case)
            })?;
        }
        ConnectionSubCommands::Delete { connection } => {
            log::trace!("connection delete command is selected. args={args:?}");
            let id = connection_identifier_from_args(connection)?;
            with_system(manifest, working_dir, &args, |system| connection_delete(system, &server, &id))?;
        }
        ConnectionSubCommands::List { long } => {
            log::trace!("connection list command is selected. args={args:?}");
            let ids = with_system(manifest, working_dir, &args, |system| connection_list(system, &server))?;
            print!("{}", format_connection_list(&ids, long)?);
        }
    }
    Ok(())
}

/// 接続を作る
fn connection_create(
    system: &mut System,
    source_id: String,
    arg_name: String,
    destination_id: String,
    connection_type: String,
    case: Option<String>,
) -> JuizResult<()> {
    log::info!("Connecting {source_id} -({arg_name}:{connection_type:})-> {destination_id}");
    // push / pull / apply 以外は Unknown になって、そのまま繋がってしまっていた
    let typ: ConnectionType = connection_type.as_str().into();
    if typ == ConnectionType::Unknown {
        return Err(juiz_core::anyhow::Error::from(
            JuizError::ConnectionTypeError {
                type_string: connection_type,
            },
        ));
    }
    let manifest = ConnectionManifest::new(
        typ,
        source_id.try_into()?,
        arg_name,
        destination_id.try_into()?,
    )
    .with_case(case);
    system
        .core_broker()
        .lock_mut()?
        .connection_create(&manifest)?;
    Ok(())
}

/// delete の引数を接続の ID にする。1 個なら connection://<src>|<arg>|<dst>、3 個なら <src> <arg> <dst>
fn connection_identifier_from_args(args: Vec<String>) -> JuizResult<ConnectionIdentifier> {
    match <[String; 3]>::try_from(args) {
        Ok([source, arg_name, destination]) => Ok(ConnectionIdentifier::new(
            source.try_into()?,
            arg_name.as_str(),
            destination.try_into()?,
        )),
        Err(args) if args.len() == 1 => args[0].clone().try_into(),
        Err(args) => Err(juiz_core::anyhow::Error::from(
            JuizError::InvalidConnectionIdentifierError {
                identifier: args.join(" "),
            },
        )),
    }
}

/// `-s` のサーバーの接続を消す
fn connection_delete(system: &mut System, server: &str, id: &ConnectionIdentifier) -> JuizResult<()> {
    log::info!("Connection delete {id}");
    let proxy = server_proxy(system, server)?;
    juiz_write(&proxy)?.connection_destroy(id)?;
    Ok(())
}

/// `-s` のサーバーの接続の一覧。同じ接続は接続元と接続先の両方から返ってくるので 1 つにまとめる
fn connection_list(system: &mut System, server: &str) -> JuizResult<Vec<ConnectionIdentifier>> {
    log::info!("Connection list");
    let proxy = server_proxy(system, server)?;
    let con_list = juiz_borrow(&proxy)?.connection_list(true)?;
    let mut ids: Vec<ConnectionIdentifier> = Vec::new();
    for id in con_list.into_iter() {
        if !ids.iter().any(|i| i.is_same_connection(&id)) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// `list` の表示。既定は ID の JSON の配列 (delete に渡せる)、`long` は 1 行に 1 つ `<src>  -(<arg>)->  <dst>`
fn format_connection_list(ids: &[ConnectionIdentifier], long: bool) -> JuizResult<String> {
    if long {
        return Ok(lines_text(ids.iter().map(|id| {
            format!("{}  -({})->  {}", id.source_identifier, id.arg_name, id.destination_identifier)
        })));
    }
    let strs: Vec<String> = ids.iter().cloned().map(|id| id.into()).collect();
    Ok(format!("{}\n", serde_json::to_string(&strs)?))
}


#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Vec<ConnectionIdentifier> {
        vec![connection_identifier_from_args(vec![
            "core://core/process/a0::a".to_owned(),
            "arg1".to_owned(),
            "core://core/process/b0::b".to_owned(),
        ])
        .unwrap()]
    }

    #[test]
    fn identifier_from_args() {
        let id = &ids()[0];
        assert_eq!(id.arg_name, "arg1");
        // 1 個なら connection://…、2 個はエラー
        let s: String = id.clone().into();
        assert!(connection_identifier_from_args(vec![s]).is_ok());
        assert!(connection_identifier_from_args(vec!["a".to_owned(), "b".to_owned()]).is_err());
    }

    #[test]
    fn format_list_short_and_long() {
        let short = format_connection_list(&ids(), false).unwrap();
        assert!(short.starts_with("[\"connection://"), "{short}");
        assert!(short.ends_with("]\n"), "{short}");
        let long = format_connection_list(&ids(), true).unwrap();
        assert_eq!(long.lines().count(), 1, "{long}");
        assert!(long.contains("core://core/process/a0::a"), "{long}");
        assert!(long.contains("  -(arg1)->  "), "{long}");
        assert!(long.ends_with("core://core/process/b0::b\n"), "{long}");
        assert_eq!(format_connection_list(&[], true).unwrap(), "");
        assert_eq!(format_connection_list(&[], false).unwrap(), "[]\n");
    }
}
