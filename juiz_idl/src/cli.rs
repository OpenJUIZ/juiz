//! コマンドライン (`juiz-idl` と `juiz idl` で同じ引数を使う)

use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};

use std::collections::HashMap;

use juiz_types::DataType;

use crate::ros2::{
    export_ros2_packages_with_services, import_ros2, Ros2ExportOptions, Ros2ImportOptions, Ros2PackageOptions,
};
use crate::{
    generate_with, load_files_with, write_files, ExternNamespace, GenerateOptions, IdlError,
    LoadOptions, OutputKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Generator {
    /// 名前付き型ごとの .avsc
    Avsc,
    /// 名前付き型ごとの JSON Schema (.schema.json)
    JsonSchema,
    /// process / container 宣言のシグネチャ (<namespace>.processes.json)
    Processes,
    /// Rust の struct / enum と JuizType の実装 (<namespace>.rs と juiz_idl.rs)
    Rust,
    /// process / container 宣言の Rust の雛形 (<namespace>.skeleton.rs)。コピーして本体を書く
    RustSkeleton,
    /// Python の dataclass / enum.Enum と型付き client stub (名前空間ごとのパッケージ <a>/<b>/__init__.py)
    Python,
    /// process / container 宣言の Python の雛形 (<namespace>.skeleton.py)。コピーして本体を書く
    PythonSkeleton,
    /// C++ の struct / enum class と cppjuiz の juiz::type_traits の特殊化 (<namespace>.h と juiz_idl.h、ヘッダのみ)
    Cpp,
    /// process / container 宣言の C++ の雛形 (<namespace>.skeleton.cpp)。コピーして本体を書く
    CppSkeleton,
    /// Haskell の record・直和型と hsjuiz のインスタンス (名前空間ごとのモジュール <A>/<B>.hs)
    Haskell,
    /// process / container 宣言の Haskell の雛形 (<CamelCase の名前空間>Component.hs)。コピーして本体を書く
    HaskellSkeleton,
    /// Zig の struct / enum と型の情報 juiz_type (名前空間ごとのファイル <a>/<b>.zig と juiz_idl.zig)
    Zig,
    /// process / container 宣言の Zig の雛形 (<名前空間>_component.zig)。コピーして本体を書く
    ZigSkeleton,
    /// TypeScript の interface・文字列リテラルの union と型参照 (<namespace>.ts と juiz_idl.ts)
    Typescript,
}

impl From<Generator> for OutputKind {
    fn from(g: Generator) -> Self {
        match g {
            Generator::Avsc => OutputKind::Avsc,
            Generator::JsonSchema => OutputKind::JsonSchema,
            Generator::Processes => OutputKind::Processes,
            Generator::Rust => OutputKind::Rust,
            Generator::RustSkeleton => OutputKind::RustSkeleton,
            Generator::Python => OutputKind::Python,
            Generator::PythonSkeleton => OutputKind::PythonSkeleton,
            Generator::Cpp => OutputKind::Cpp,
            Generator::CppSkeleton => OutputKind::CppSkeleton,
            Generator::Haskell => OutputKind::Haskell,
            Generator::HaskellSkeleton => OutputKind::HaskellSkeleton,
            Generator::Zig => OutputKind::Zig,
            Generator::ZigSkeleton => OutputKind::ZigSkeleton,
            Generator::Typescript => OutputKind::TypeScript,
        }
    }
}

/// .jidl / .avsc から型のスキーマとコードを生成する
#[derive(Args, Clone, Debug)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub struct IdlArgs {
    #[command(subcommand)]
    pub command: Option<IdlCommand>,

    /// 入力ファイル (.jidl または .avsc)。import した先も読む
    #[arg(required = true)]
    pub files: Vec<PathBuf>,

    /// 出力先のディレクトリ
    #[arg(short = 'o', long = "out-dir", default_value = ".")]
    pub out_dir: PathBuf,

    /// 書き出すもの (カンマ区切りか繰り返し)。省略時は avsc,json-schema,processes
    #[arg(short = 'g', long = "gen", value_enum, value_delimiter = ',')]
    pub generators: Vec<Generator>,

    /// 書き出さずに検査だけして、型の識別子を表示する
    #[arg(long)]
    pub check: bool,

    /// import の探し先 (繰り返し可)。import を書いたファイルからの相対パスになければ、この順に探す。
    /// 環境変数 JUIZ_IDL_PATH のディレクトリもこの後に探し、最後に組み込みの型 (juiz_std/…) を探す
    #[arg(short = 'I', long = "import-dir")]
    pub import_dirs: Vec<PathBuf>,

    /// ほかのパッケージが持っている名前空間 (繰り返し可)。その型は書き出さない。
    /// Rust を書き出すときは <名前空間>=<Rust のパス> (例 juiz_std=::juiz_std_types::juiz_std)
    #[arg(long = "extern", value_name = "NAMESPACE[=RUST_PATH]")]
    pub externs: Vec<String>,
}

#[derive(Subcommand, Clone, Debug)]
pub enum IdlCommand {
    /// ROS 2 の .msg / .srv / .idl を .jidl に変換する (ros2/<package>/msg/<Name>.jidl などに書き出す)
    ImportRos2(ImportRos2Args),
    /// juiz の型を ROS 2 のメッセージのパッケージ (<package>/package.xml・CMakeLists.txt・msg/<Name>.msg) に書き出す。
    /// colcon でビルドした型は、ROS 2 ブローカーが同じ型の Topic に付ける型と同じ (型ハッシュ RIHS01 も同じ)
    ExportRos2(ExportRos2Args),
}

#[derive(Args, Clone, Debug)]
pub struct ExportRos2Args {
    /// 入力ファイル (.jidl・.avsc。juiz idl では .juizapp も、その types/ の型を読む)。
    /// --from-system のときは書かない
    #[arg(required_unless_present = "from_system")]
    pub files: Vec<PathBuf>,

    /// 動いている juiz (juiz -s <サーバー> で選ぶ) の型の登録所 (type/list・type/schema) から読む。juiz idl だけで使える
    #[arg(long, conflicts_with = "files")]
    pub from_system: bool,

    /// 出力先のディレクトリ (この下に <package>/ を書く)
    #[arg(short = 'o', long = "out-dir", default_value = ".")]
    pub out_dir: PathBuf,

    /// 書き出す型 (完全名、繰り返し可)。参照している型も書く。省略時は読んだレコードを全部
    /// (juiz_std と ros2.* の型は、参照されたときだけ)
    #[arg(short = 't', long = "type", value_name = "FULL_NAME")]
    pub types: Vec<String>,

    /// import の探し先 (繰り返し可、juiz idl の -I と同じ)
    #[arg(short = 'I', long = "import-dir")]
    pub import_dirs: Vec<PathBuf>,

    /// juiz_std の型を ROS 2 の標準メッセージ (geometry_msgs/Twist など) にしない
    #[arg(long)]
    pub no_std_map: bool,

    /// 名前の規則の代わりに使う ROS の型 (<juiz の完全名>=<pkg>/msg/<Name>、繰り返し可)。
    /// ブローカーの対応表 (type_maps) で .msg の無い ROS の型に対応させた型と同じにする
    #[arg(long = "rename", value_name = "JUIZ=ROS")]
    pub renames: Vec<String>,

    /// すでに ROS 2 の側にある ROS の型にする (<juiz の完全名>=<pkg>/msg/<Name>、繰り返し可)。.msg は書かず依存にする。
    /// ブローカーの対応表で .msg のある ROS の型に対応させた型と同じにする
    #[arg(long = "map", value_name = "JUIZ=ROS")]
    pub maps: Vec<String>,

    /// 取り込んだ型 (ros2.<pkg>.msg) の .msg も書く (既定では元のパッケージを依存にするだけ)
    #[arg(long)]
    pub include_ros2: bool,

    /// Process の型 (.jidl の process 宣言。--from-system では動いている juiz の型付きの Process) の .srv も書く
    /// (ROS 2 ブローカーが Process を ROS 2 の service として出すときの型、ros2-broker.md §17.4)
    #[arg(long)]
    pub services: bool,

    /// package.xml の version
    #[arg(long = "pkg-version", default_value = "0.0.0")]
    pub pkg_version: String,

    /// package.xml の maintainer (名前 <メール>)
    #[arg(long, default_value = "juiz <nobody@example.com>")]
    pub maintainer: String,

    /// package.xml の license
    #[arg(long, default_value = "TODO")]
    pub license: String,
}

/// `<juiz>=<pkg>/msg/<Name>` (`<pkg>/<Name>` も可) を読む
fn parse_type_pair(s: &str) -> Result<(String, String), IdlError> {
    let bad = || IdlError::Generate {
        message: format!("'{s}' is not <juiz full name>=<package>/msg/<Name>"),
    };
    let (juiz, ros) = s.split_once('=').ok_or_else(bad)?;
    let parts: Vec<&str> = ros.trim().split('/').collect();
    let (package, name) = match parts.as_slice() {
        [p, "msg", n] | [p, n] => (*p, *n),
        _ => return Err(bad()),
    };
    if juiz.trim().is_empty()
        || !crate::ros2::is_package_name(package)
        || !crate::ros2::is_message_name(name)
    {
        return Err(bad());
    }
    Ok((juiz.trim().to_owned(), format!("{package}/msg/{name}")))
}

impl ExportRos2Args {
    /// 引数の書き出し方
    pub fn package_options(&self) -> Result<Ros2PackageOptions, IdlError> {
        let pairs = |v: &[String]| -> Result<HashMap<String, String>, IdlError> {
            v.iter().map(|s| parse_type_pair(s)).collect()
        };
        Ok(Ros2PackageOptions {
            export: Ros2ExportOptions {
                std_map: !self.no_std_map,
                names: pairs(&self.maps)?,
                renames: pairs(&self.renames)?,
            },
            include_ros2: self.include_ros2,
            version: self.pkg_version.clone(),
            maintainer: self.maintainer.clone(),
            license: self.license.clone(),
        })
    }
}

/// `juiz idl export-ros2` の型を読み終えた後: `types` (読んだ名前付き型) から `args.types` を選び、パッケージを書く
pub fn run_export_ros2_types(args: &ExportRos2Args, types: &[DataType]) -> Result<(), IdlError> {
    run_export_ros2_types_and_services(args, types, &[])
}

/// .jidl の process 宣言 (と container の Process) を、サービスを書くための Process の型にする (ros2-broker.md §17.4)
pub fn service_specs_of(signatures: &[crate::model::Signatures]) -> Result<Vec<crate::ros2::Ros2ServiceSpec>, IdlError> {
    let mut out = Vec::new();
    let processes = signatures
        .iter()
        .flat_map(|s| s.processes.iter().chain(s.containers.iter().flat_map(|c| c.container_processes.iter())));
    for p in processes {
        let schema_type = |s: &juiz_types::TypeSchema| {
            s.validate().map_err(|e| IdlError::Generate { message: format!("process '{}': {e}", p.type_name) })
        };
        let mut arguments = Vec::new();
        for a in p.arguments.iter() {
            arguments.push((a.name.clone(), schema_type(&a.schema)?));
        }
        out.push(crate::ros2::Ros2ServiceSpec {
            type_name: p.type_name.clone(),
            arguments,
            output: schema_type(&p.output_schema)?,
        });
    }
    Ok(out)
}

/// [`run_export_ros2_types`] に、Process の型から作るサービス (`--services`) を足したもの
pub fn run_export_ros2_types_and_services(
    args: &ExportRos2Args,
    types: &[DataType],
    services: &[crate::ros2::Ros2ServiceSpec],
) -> Result<(), IdlError> {
    let options = args.package_options()?;
    let strict = !args.types.is_empty();
    let selected: Vec<DataType> = if strict {
        let mut out = Vec::new();
        for name in args.types.iter() {
            let (full, fingerprint) = match name.split_once('@') {
                Some((f, p)) => (f, Some(p)),
                None => (name.as_str(), None),
            };
            let found = types.iter().find(|t| {
                t.full_name().as_deref() == Some(full)
                    && fingerprint.is_none_or(|p| t.fingerprint() == p)
            });
            match found {
                Some(t) => out.push(t.clone()),
                None => {
                    return Err(IdlError::Generate {
                        message: format!("the type '{name}' is not found"),
                    })
                }
            }
        }
        out
    } else {
        types.to_vec()
    };
    let packages = export_ros2_packages_with_services(&selected, services, &options, strict)?;
    for w in packages.warnings.iter() {
        eprintln!("warning: {w}");
    }
    for (juiz, ros) in packages.ros_types.iter() {
        eprintln!("{juiz} -> {ros}");
    }
    for (ros, process) in packages.services.iter() {
        eprintln!("process {process} -> {ros}");
    }
    write_files(&packages.files, &args.out_dir)?;
    for f in packages.files.iter() {
        println!("{}", f.path_in(&args.out_dir).display());
    }
    Ok(())
}

/// `juiz idl export-ros2` を実行する (.jidl・.avsc から)。.juizapp と --from-system は juiz idl が読む
pub fn run_export_ros2(args: &ExportRos2Args) -> Result<(), IdlError> {
    if args.from_system
        || args
            .files
            .iter()
            .any(|f| f.extension().is_some_and(|e| e == "juizapp"))
    {
        return Err(IdlError::Generate {
            message: "--from-system and .juizapp files are read only by 'juiz idl export-ros2' (not juiz-idl)"
                .to_owned(),
        });
    }
    let load = LoadOptions {
        import_dirs: args.import_dirs.clone(),
    }
    .with_env_import_path();
    let model = load_files_with(&args.files, &load)?;
    let services = if args.services { service_specs_of(&model.signatures)? } else { Vec::new() };
    run_export_ros2_types_and_services(args, &model.types, &services)
}

#[derive(Args, Clone, Debug)]
pub struct ImportRos2Args {
    /// 入力ファイル (<package>/msg/<Name>.msg、<package>/srv/<Name>.srv、または .idl)。--from-system のときは書かない
    #[arg(required_unless_present = "from_system")]
    pub files: Vec<PathBuf>,

    /// 動いている juiz (juiz -s <サーバー> で選ぶ) の型の登録所 (type/list・type/schema) から、ROS 2 ブローカーが
    /// 取り込んだ ROS 2 のメッセージの型 (ros2.<package>.msg) を読む。.msg が手元に無く、ブローカーが ROS 2 の
    /// 型記述サービスから作った型を .jidl にする (ros2-broker.md §7.7)。juiz idl だけで使える
    #[arg(long, conflicts_with = "files")]
    pub from_system: bool,

    /// --from-system で書く型 (<package>/msg/<Name> か juiz の完全名、繰り返し可)。参照している型も書く。
    /// 省略時は ROS 2 のメッセージの型を全部
    #[arg(short = 't', long = "type", value_name = "TYPE", requires = "from_system")]
    pub types: Vec<String>,

    /// 出力先のディレクトリ (この下の ros2/<package>/… に書く)
    #[arg(short = 'o', long = "out-dir", default_value = ".")]
    pub out_dir: PathBuf,

    /// 参照しているメッセージの探し先 (繰り返し可)。<dir>/<package>/msg/<Name>.msg (か .idl) を探す。
    /// 環境変数 AMENT_PREFIX_PATH の <prefix>/share もこの後に探す
    #[arg(short = 'I', long = "include-dir")]
    pub include_dirs: Vec<PathBuf>,

    /// 標準メッセージ (std_msgs/Header、geometry_msgs/Pose など) を juiz_std の型に置き換えない
    #[arg(long)]
    pub no_std_map: bool,
}

/// `juiz idl import-ros2` を実行する。書いた .jidl は読み直して検査する。--from-system は juiz idl が読む
pub fn run_import_ros2(args: &ImportRos2Args) -> Result<(), IdlError> {
    if args.from_system {
        return Err(IdlError::Generate {
            message: "--from-system is read only by 'juiz idl import-ros2' (not juiz-idl)".to_owned(),
        });
    }
    let options = Ros2ImportOptions {
        search_dirs: args.include_dirs.clone(),
        std_map: !args.no_std_map,
        ..Default::default()
    }
    .with_ament_prefix_path();
    let imported = import_ros2(&args.files, &options)?;
    for w in imported.warnings.iter() {
        eprintln!("warning: {w}");
    }
    write_files(&imported.files, &args.out_dir)?;
    let written: Vec<PathBuf> = imported
        .files
        .iter()
        .map(|f| f.path_in(&args.out_dir))
        .collect();
    load_files_with(&written, &LoadOptions::default())?;
    for p in written.iter() {
        println!("{}", p.display());
    }
    Ok(())
}

/// `juiz idl import-ros2 --from-system` の型を読み終えた後: `types` (型の登録所の名前付き型) のうち ROS 2 の
/// メッセージの型 (`args.types` で選んだもの) を .jidl にして書く (ros2-broker.md §7.7、#671)
pub fn run_import_ros2_types(args: &ImportRos2Args, types: &[DataType]) -> Result<(), IdlError> {
    let is_ros = |t: &DataType| {
        matches!(t, DataType::Record(r) if r.namespace.starts_with("ros2.") && r.namespace.ends_with(".msg"))
    };
    let selected: Vec<DataType> = if args.types.is_empty() {
        types.iter().filter(|t| is_ros(t)).cloned().collect()
    } else {
        let mut out = Vec::new();
        for name in args.types.iter() {
            // <package>/msg/<Name> (か <package>/<Name>) は ros2.<package>.msg.<Name>
            let parts: Vec<&str> = name.split('/').collect();
            let full = match parts.as_slice() {
                [p, "msg", n] | [p, n] => format!("ros2.{p}.msg.{n}"),
                _ => name.clone(),
            };
            match types.iter().find(|t| t.full_name().as_deref() == Some(full.as_str())) {
                Some(t) => out.push(t.clone()),
                None => {
                    return Err(IdlError::Generate {
                        message: format!("the type '{name}' ({full}) is not in the type registry of the system"),
                    })
                }
            }
        }
        out
    };
    if selected.is_empty() {
        return Err(IdlError::Generate {
            message: "the system has no ROS 2 message types (ros2.<package>.msg); take a ROS 2 topic in with the ros2 broker first"
                .to_owned(),
        });
    }
    let imported = crate::ros2::import_ros2_types(&selected)?;
    for w in imported.warnings.iter() {
        eprintln!("warning: {w}");
    }
    write_files(&imported.files, &args.out_dir)?;
    let written: Vec<PathBuf> = imported
        .files
        .iter()
        .map(|f| f.path_in(&args.out_dir))
        .collect();
    load_files_with(&written, &LoadOptions::default())?;
    for p in written.iter() {
        println!("{}", p.display());
    }
    Ok(())
}

/// `IdlArgs` のとおりに実行する
pub fn run(args: &IdlArgs) -> Result<(), IdlError> {
    match &args.command {
        Some(IdlCommand::ImportRos2(a)) => return run_import_ros2(a),
        Some(IdlCommand::ExportRos2(a)) => return run_export_ros2(a),
        None => {}
    }
    let load = LoadOptions {
        import_dirs: args.import_dirs.clone(),
    }
    .with_env_import_path();
    let model = load_files_with(&args.files, &load)?;
    let options = GenerateOptions {
        externs: args
            .externs
            .iter()
            .map(|e| ExternNamespace::parse(e))
            .collect::<Result<_, _>>()?,
        ..Default::default()
    };
    if args.check {
        for t in model.types.iter() {
            println!("{}@{}", t.display_name(), t.fingerprint());
        }
        for s in model.signatures.iter() {
            for p in s.processes.iter() {
                println!("process {}.{}", s.namespace, p.type_name);
            }
            for c in s.containers.iter() {
                println!("container {}.{}", s.namespace, c.type_name);
            }
        }
        return Ok(());
    }
    let kinds: Vec<OutputKind> = if args.generators.is_empty() {
        vec![
            OutputKind::Avsc,
            OutputKind::JsonSchema,
            OutputKind::Processes,
        ]
    } else {
        args.generators.iter().map(|g| (*g).into()).collect()
    };
    let files = generate_with(&model, &kinds, &options)?;
    write_files(&files, &args.out_dir)?;
    for f in files.iter() {
        println!("{}", f.path_in(&args.out_dir).display());
    }
    Ok(())
}
