//! Container を含まない Composite の Factory (issue #167)
//!
//! 仕様は `docs/spec/composition.md` の §5 (評価)、§6 (エラーの位置)。
//! 子の Factory の本体関数を式の木の順に呼ぶ合成クロージャを作り、インスタンスは今の [`ProcessImpl`] で作る。
//! 子のインスタンスは作らない。
//!
//! match ノード (仕様 §3.5、issue #720) は、`on` を 1 回だけ評価して枝を決め、選んだ式だけを評価する。
//!
//! 式の木の評価 ([`CompositeBody`]) は、スロットを持つ Composite の Factory
//! (`CompositeContainerProcessFactory`、issue #168) と共通にしている。

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use juiz_sdk::anyhow::{self, anyhow};
use juiz_sdk::manifests::{
    match_case_path, match_default_path, match_on_path, CompositeArgument, CompositeManifest,
    CompositeMatch, CompositeNode, CompositeRoot, CompositeScope, CompositeTyping,
    COMPOSITE_ROOT_PATH,
};
use juiz_sdk::utils::check_manifest_before_call;

use crate::connections::ConnectionFactoryImpl;
use crate::containers::BindedContainerFunctionType;
use crate::prelude::*;
use crate::processes::implementations::process_impl::ProcessImpl;
use crate::processes::ProcessBodyFunctionTrait;
use crate::types::check_connectable;
use juiz_sdk::types::Compatibility;

/// 戻り値の要約の最大の長さ (trace 用)
const TRACE_SUMMARY_MAX_LEN: usize = 200;

/// スロット名 → Container の参照。CompositeContainerProcess の評価で子に渡す (issue #168)
pub(crate) type CompositeSlotMap = BTreeMap<String, ContainerPtr>;

/// Composite の子の Factory。子は Process か ContainerProcess のどちらか
#[derive(Clone)]
pub enum CompositeChildFactory {
    Process(ProcessFactoryPtr),
    ContainerProcess(ContainerProcessFactoryPtr),
}

impl CompositeChildFactory {
    fn manifest(&self) -> JuizResult<ProcessManifest> {
        match self {
            CompositeChildFactory::Process(pf) => pf.lock()?.manifest(),
            CompositeChildFactory::ContainerProcess(cpf) => cpf.lock()?.manifest(),
        }
    }
}

/// ノードの子の本体関数
enum NodeFunction {
    Process(Arc<ProcessBodyFunctionTrait>),
    /// ContainerProcess の子。スロットの Container を渡して呼ぶ
    ContainerProcess {
        slot: String,
        function: BindedContainerFunctionType,
    },
}

/// 本体関数を取り出した、評価できる形のノード
struct CompiledNode {
    /// 式の木の中の位置 (`body.img` など)
    path: String,
    /// 子の type_name
    process: String,
    /// 子の引数の検査用 (`check_manifest_before_call`)。子のインスタンスの manifest
    manifest: ProcessManifest,
    function: NodeFunction,
    /// 子の arguments の宣言順に並べた引数
    args: Vec<(String, CompiledArgument)>,
    /// 子の Factory。本体関数はプラグインのライブラリの中にあるので、
    /// ライブラリを持つ Factory を本体関数より後に放すために持っておく (フィールドは宣言順に drop される)
    _factory: CompositeChildFactory,
}

enum CompiledArgument {
    Node(Box<CompiledNode>),
    Const(Value),
    Expose(String),
    Match(Box<CompiledMatch>),
    Ref(String),
}

/// 評価できる形の match (仕様 §3.5)
struct CompiledMatch {
    /// 式の木の中の位置 (`body.pose` など)
    path: String,
    on: CompiledNode,
    /// `on` の union の枝 (レコードの完全名)
    branches: HashSet<String>,
    cases: Vec<CompiledCase>,
    default: Option<CompiledArgument>,
}

struct CompiledCase {
    /// `None` は `case: null`
    case: Option<String>,
    as_name: Option<String>,
    then: CompiledArgument,
}

/// `as` で付けた名前 → 包みを外した中身 (評価のとき)
type ValueScope = BTreeMap<String, Value>;

/// 合成した本体。Composite の type_name とノードの木を持つ
pub(crate) struct CompositeBody {
    type_name: String,
    /// 根。ノードか match
    root: CompiledArgument,
}

impl CompositeBody {
    /// Composite の定義と子の Factory から、manifest と合成した本体を作る
    ///
    /// 公開引数などの検査 (`build_process_manifest`)、入れ子の循環の検出、本体関数の取り出しをする。
    pub(crate) fn build<F>(
        composite: &CompositeManifest,
        lookup: &F,
    ) -> JuizResult<(ProcessManifest, CompositeBody)>
    where
        F: Fn(&str) -> Option<CompositeChildFactory>,
    {
        let lookup_manifest =
            |type_name: &str| -> Option<ProcessManifest> { lookup(type_name)?.manifest().ok() };
        let manifest = composite.build_process_manifest(&lookup_manifest)?;
        let composition = manifest.composition.as_ref().ok_or_else(|| {
            invalid(
                &composite.type_name,
                "",
                "composition is missing in the built manifest".to_owned(),
            )
        })?;
        check_cycle(
            &composite.type_name,
            &composition.body,
            COMPOSITE_ROOT_PATH,
            &lookup_manifest,
        )?;
        check_types(&composite.type_name, &composition.body, &lookup_manifest)?;
        let root = match &composition.body {
            CompositeRoot::Node(node) => CompiledArgument::Node(Box::new(compile(
                &composite.type_name,
                node,
                COMPOSITE_ROOT_PATH,
                lookup,
            )?)),
            CompositeRoot::Match(m) => CompiledArgument::Match(Box::new(compile_match(
                &composite.type_name,
                m,
                COMPOSITE_ROOT_PATH,
                lookup,
            )?)),
        };
        let body = CompositeBody {
            type_name: manifest.type_name.clone(),
            root,
        };
        Ok((manifest, body))
    }

    /// 合成した本体を呼ぶ。`slots` は ContainerProcess の子に渡す Container (スロットが無ければ空)
    pub(crate) fn call(
        &self,
        slots: &CompositeSlotMap,
        args: &CapsuleMap,
        trace: bool,
    ) -> JuizResult<Capsule> {
        self.eval_expr(&self.root, slots, args, &ValueScope::new(), trace)
    }

    /// 式 (根・match の `then`・`default`) を評価する
    fn eval_expr(
        &self,
        expr: &CompiledArgument,
        slots: &CompositeSlotMap,
        args: &CapsuleMap,
        scope: &ValueScope,
        trace: bool,
    ) -> JuizResult<Capsule> {
        match expr {
            CompiledArgument::Node(node) => self.eval(node, slots, args, scope, trace),
            CompiledArgument::Match(m) => self.eval_match(m, slots, args, scope, trace),
            CompiledArgument::Const(v) => Ok(v.clone().into()),
            // 名前は定義時に検査済み
            CompiledArgument::Ref(name) => {
                Ok(scope.get(name).cloned().unwrap_or(Value::Null).into())
            }
            // then・default に expose は書けない (定義時に検査済み)。ノードの引数の expose は eval で扱う
            CompiledArgument::Expose(name) => Err(anyhow!(JuizError::InvalidValueError {
                message: format!("expose '{name}' cannot be evaluated as an expression"),
            })),
        }
    }

    /// match を評価する (仕様 §5.1 の eval_match)。`on` を 1 回だけ評価し、選んだ枝の式だけを評価する
    fn eval_match(
        &self,
        m: &CompiledMatch,
        slots: &CompositeSlotMap,
        args: &CapsuleMap,
        scope: &ValueScope,
        trace: bool,
    ) -> JuizResult<Capsule> {
        let on = self.eval(&m.on, slots, args, scope, trace)?;
        let (branch, inner) = self.branch_of(m, &on)?;
        let selected = m.cases.iter().find(|c| c.case == branch);
        let result = match selected {
            Some(c) => {
                if trace {
                    log::info!(
                        "Composite({}) {} (match) -> case {}",
                        self.type_name,
                        m.path,
                        c.case.as_deref().unwrap_or("null")
                    );
                }
                match (c.as_name.as_ref(), inner) {
                    (Some(name), Some(inner)) => {
                        let mut inner_scope = scope.clone();
                        inner_scope.insert(name.clone(), inner);
                        self.eval_expr(&c.then, slots, args, &inner_scope, trace)?
                    }
                    _ => self.eval_expr(&c.then, slots, args, scope, trace)?,
                }
            }
            None => match m.default.as_ref() {
                Some(d) => {
                    if trace {
                        log::info!(
                            "Composite({}) {} (match) -> default",
                            self.type_name,
                            m.path
                        );
                    }
                    self.eval_expr(d, slots, args, scope, trace)?
                }
                None => {
                    if trace {
                        log::info!(
                            "Composite({}) {} (match) -> no case for {}",
                            self.type_name,
                            m.path,
                            branch.as_deref().unwrap_or("null")
                        );
                    }
                    Value::Null.into()
                }
            },
        };
        if trace {
            log::info!(
                "Composite({}) {} (match) -> {}",
                self.type_name,
                m.path,
                summarize(&result)
            );
        }
        Ok(result)
    }

    /// `on` の値から枝 (`None` は null) と包みを外した中身を取り出す。
    /// null でも包んだ辞書でもない、union に無い完全名なら match の位置のエラー (仕様 §5.1)
    fn branch_of(
        &self,
        m: &CompiledMatch,
        on: &Capsule,
    ) -> JuizResult<(Option<String>, Option<Value>)> {
        let error = |reason: String| {
            anyhow!(JuizError::CompositeNodeError {
                type_name: self.type_name.clone(),
                path: m.path.clone(),
                child_type_name: "match".to_owned(),
                error: reason,
            })
        };
        let value = on
            .try_as_value()
            .map_err(|e| error(format!("cannot read the value of 'on': {e}")))?;
        match value {
            Some(Value::Null) => Ok((None, None)),
            Some(Value::Object(obj)) if obj.len() == 1 => {
                let (key, inner) = obj.iter().next().unwrap();
                if !m.branches.contains(key) {
                    return Err(error(format!(
                        "the value of 'on' is wrapped by '{key}', which is not a branch of the union"
                    )));
                }
                Ok((Some(key.clone()), Some(inner.clone())))
            }
            Some(v) => Err(error(format!(
                "the value of 'on' is not a value of a union of records: {}",
                summarize_value(v)
            ))),
            None => Err(error(format!(
                "the value of 'on' is not a value of a union of records: {}",
                summarize(on)
            ))),
        }
    }

    /// ノードを評価する (仕様 §5.1)。引数を子の宣言順・深さ優先に評価してから子を呼ぶ
    fn eval(
        &self,
        node: &CompiledNode,
        slots: &CompositeSlotMap,
        args: &CapsuleMap,
        scope: &ValueScope,
        trace: bool,
    ) -> JuizResult<Capsule> {
        let mut values: Vec<(String, CapsulePtr)> = Vec::with_capacity(node.args.len());
        for (name, arg) in node.args.iter() {
            let value = match arg {
                CompiledArgument::Expose(exposed) => {
                    args.get(exposed).map_err(|e| self.node_error(node, e))?
                }
                // 下のノードのエラーは、そのノードの位置が付いているのでそのまま返す
                other => self.eval_expr(other, slots, args, scope, trace)?.into(),
            };
            values.push((name.clone(), value));
        }
        let child_args: CapsuleMap = values.into();
        let result = check_manifest_before_call(&node.manifest, &child_args)
            .and_then(|_| match &node.function {
                NodeFunction::Process(f) => f(child_args),
                // 子は自分の Container を自分でロックする (仕様 §7.3)
                NodeFunction::ContainerProcess { slot, function } => {
                    let container = slots.get(slot).ok_or_else(|| {
                        anyhow!(JuizError::InvalidValueError {
                            message: format!("container slot '{slot}' is not bound"),
                        })
                    })?;
                    function(container.clone(), child_args)
                }
            })
            .map_err(|e| self.node_error(node, e))?;
        if trace {
            log::info!(
                "Composite({}) {} ({}) -> {}",
                self.type_name,
                node.path,
                node.process,
                summarize(&result)
            );
        }
        Ok(result)
    }

    /// 子のエラーに式の木の中の位置を付ける (仕様 §6)
    fn node_error(&self, node: &CompiledNode, error: anyhow::Error) -> anyhow::Error {
        let message = error.to_string();
        error.context(JuizError::CompositeNodeError {
            type_name: self.type_name.clone(),
            path: node.path.clone(),
            child_type_name: node.process.clone(),
            error: message,
        })
    }
}

/// 値の要約 (長ければ切る)
fn summarize_value(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > TRACE_SUMMARY_MAX_LEN {
        let head: String = s.chars().take(TRACE_SUMMARY_MAX_LEN).collect();
        return format!("{head}...");
    }
    s
}

/// trace で出す戻り値の要約
fn summarize(capsule: &Capsule) -> String {
    // ネイティブ値は encode しない (lazy-evaluation.md §5)
    if let Some(cell) = capsule.native_cell() {
        return format!("native({})", cell.describe());
    }
    if let Some(v) = capsule.as_value() {
        return summarize_value(v);
    }
    if let Some(img) = capsule.as_image() {
        return format!("image({}x{})", img.width(), img.height());
    }
    if capsule.is_empty() {
        return "empty".to_owned();
    }
    "(value)".to_owned()
}

/// Container を含まない Composite の Factory (仕様 §2、§3)
pub struct CompositeProcessFactory {
    core: ObjectCore,
    manifest: ProcessManifest,
    body: Arc<CompositeBody>,
}

impl CompositeProcessFactory {
    /// Composite の定義と子の Factory から Factory を作る
    ///
    /// `lookup` は子の type_name から、同じ juiz プロセスに登録された ProcessFactory を返す。
    /// 先に登録した Composite も子にできる (入れ子)。スロットを持つ Composite は
    /// `CompositeContainerProcessFactory` (issue #168) で作る。
    pub fn new<F>(composite: &CompositeManifest, lookup: F) -> JuizResult<Self>
    where
        F: Fn(&str) -> Option<ProcessFactoryPtr>,
    {
        if composite.has_containers() {
            return Err(invalid(
                &composite.type_name,
                "",
                "a composite with container slots must be registered as a composite container process factory"
                    .to_owned(),
            ));
        }
        let (manifest, body) = CompositeBody::build(composite, &|name: &str| {
            lookup(name).map(CompositeChildFactory::Process)
        })?;
        Ok(CompositeProcessFactory {
            core: ObjectCore::create_factory(
                JuizObjectClass::ProcessFactory("CompositeProcessFactory"),
                manifest.type_name.clone(),
            ),
            body: Arc::new(body),
            manifest,
        })
    }

    fn function(&self, trace: bool) -> Arc<ProcessBodyFunctionTrait> {
        let body = self.body.clone();
        Arc::new(move |args: CapsuleMap| body.call(&CompositeSlotMap::new(), &args, trace))
    }
}

pub(crate) fn invalid(type_name: &str, path: &str, message: String) -> anyhow::Error {
    anyhow!(JuizError::CompositeManifestInvalidError {
        type_name: type_name.to_owned(),
        path: path.to_owned(),
        message,
    })
}

/// 入れ子の Composite をたどって、自分自身を含んでいないか調べる (仕様 §3.2)
fn check_cycle<F>(type_name: &str, root: &CompositeRoot, path: &str, lookup: &F) -> JuizResult<()>
where
    F: Fn(&str) -> Option<ProcessManifest>,
{
    for process in root.child_processes() {
        if process == type_name {
            return Err(invalid(
                type_name,
                path,
                format!("composite '{type_name}' refers to itself (cycle)"),
            ));
        }
        if let Some(composition) = lookup(process).and_then(|m| m.composition) {
            check_cycle(type_name, &composition.body, path, lookup)?;
        }
    }
    Ok(())
}

/// 子の戻り値 (writer) と、それを受ける親の引数 (reader) の型を比べる (C8 #172、datatype.md §8)
///
/// 接続時の検査と同じ [`check_connectable`] を呼ぶ。互換でなければ、受ける側の引数の位置
/// (`body.img` など) を付けた `CompositeManifestInvalidError` にする (元の `TypeIncompatibleError` は
/// その下に残る)。型なしの子とはいつでも組める。互換 (指紋が違う) なら通す
/// (値は辞書を通る。遅延評価では codec 経由)。
///
/// match を親の引数に渡すときは match の結果の型を、`ref` を渡すときはその case のレコードを writer にする
/// (仕様 §3.4 の 5)。
fn check_types<F>(type_name: &str, root: &CompositeRoot, lookup: &F) -> JuizResult<()>
where
    F: Fn(&str) -> Option<ProcessManifest>,
{
    let checker = TypeChecker {
        type_name,
        lookup,
        typing: CompositeTyping::new(type_name, lookup),
    };
    let scope = CompositeScope::new();
    match root {
        CompositeRoot::Node(node) => checker.node(node, COMPOSITE_ROOT_PATH, &scope),
        CompositeRoot::Match(m) => checker.matches(m, COMPOSITE_ROOT_PATH, &scope),
    }
}

struct TypeChecker<'a, F> {
    type_name: &'a str,
    lookup: &'a F,
    typing: CompositeTyping<'a, F>,
}

impl<'a, F> TypeChecker<'a, F>
where
    F: Fn(&str) -> Option<ProcessManifest>,
{
    fn manifest(&self, process: &str, path: &str) -> JuizResult<ProcessManifest> {
        // 正規化した木の子は build_process_manifest で見つかっている
        (self.lookup)(process).ok_or_else(|| {
            invalid(
                self.type_name,
                path,
                format!("child process '{process}' is not found"),
            )
        })
    }

    fn node(&self, node: &CompositeNode, path: &str, scope: &CompositeScope) -> JuizResult<()> {
        let type_name = self.type_name;
        let parent = self.manifest(&node.process, path)?;
        for (name, arg) in node.args.iter() {
            let arg_path = format!("{path}.{name}");
            let (writer, what) = match arg {
                CompositeArgument::Node(child) => (
                    self.manifest(&child.process, &arg_path)?.output_schema,
                    format!("output of '{}'", child.process),
                ),
                CompositeArgument::Match(m) => (
                    self.typing.match_schema(m, &arg_path, scope)?,
                    "result of match".to_owned(),
                ),
                CompositeArgument::Ref(r) => (scope.get(r).cloned(), format!("ref '{r}'")),
                CompositeArgument::Const(_) | CompositeArgument::Expose(_) => continue,
            };
            let reader = parent
                .arguments
                .iter()
                .find(|a| &a.name == name)
                .and_then(|a| a.schema.as_ref());
            match check_connectable(writer.as_ref(), reader) {
                Ok(Compatibility::Compatible) => log::debug!(
                    "Composite({type_name}) at {arg_path}: {what} ({}) is compatible with argument '{name}' of '{}' ({}). The value goes through the dictionary",
                    writer.as_ref().map(|w| w.identifier()).unwrap_or_default(),
                    node.process,
                    reader.map(|r| r.identifier()).unwrap_or_default(),
                ),
                Ok(_) => {}
                Err(e) => {
                    let message = format!(
                        "{what} does not match argument '{name}' of '{}': {e}",
                        node.process
                    );
                    return Err(e.context(JuizError::CompositeManifestInvalidError {
                        type_name: type_name.to_owned(),
                        path: arg_path,
                        message,
                    }));
                }
            }
            match arg {
                CompositeArgument::Node(child) => self.node(child, &arg_path, scope)?,
                CompositeArgument::Match(m) => self.matches(m, &arg_path, scope)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// match の中のノードを検査する。結果の型の検査は match_schema (親の引数の比較のとき、根なら build_process_manifest)
    fn matches(&self, m: &CompositeMatch, path: &str, scope: &CompositeScope) -> JuizResult<()> {
        self.node(&m.on, &match_on_path(path), scope)?;
        let union = self.typing.on_union(&m.on, path)?;
        for c in m.cases.iter() {
            let case_path = match_case_path(path, &c.label());
            let case_scope = self.typing.case_scope(&union, c, &case_path, scope)?;
            self.expr(&c.then, &case_path, &case_scope)?;
        }
        if let Some(d) = m.default.as_ref() {
            self.expr(d, &match_default_path(path), scope)?;
        }
        Ok(())
    }

    fn expr(&self, e: &CompositeArgument, path: &str, scope: &CompositeScope) -> JuizResult<()> {
        match e {
            CompositeArgument::Node(n) => self.node(n, path, scope),
            CompositeArgument::Match(m) => self.matches(m, path, scope),
            _ => Ok(()),
        }
    }
}

/// 正規化したノードから本体関数を取り出し、評価できる形にする
fn compile<F>(
    type_name: &str,
    node: &CompositeNode,
    path: &str,
    lookup: &F,
) -> JuizResult<CompiledNode>
where
    F: Fn(&str) -> Option<CompositeChildFactory>,
{
    let child = lookup(&node.process).ok_or_else(|| {
        invalid(
            type_name,
            path,
            format!("child process '{}' is not found", node.process),
        )
    })?;
    let (child_manifest, function) = match &child {
        CompositeChildFactory::Process(pf) => {
            let f = pf.lock()?;
            (f.manifest()?, NodeFunction::Process(f.body()?))
        }
        CompositeChildFactory::ContainerProcess(cpf) => {
            // スロット名は build_process_manifest で検査済み
            let slot = node.container.clone().ok_or_else(|| {
                invalid(
                    type_name,
                    path,
                    format!(
                        "child '{}' is a container process, so 'container' (slot name) is required",
                        node.process
                    ),
                )
            })?;
            let f = cpf.lock()?;
            (
                f.manifest()?,
                NodeFunction::ContainerProcess {
                    slot,
                    function: f.body()?,
                },
            )
        }
    };
    let mut args = Vec::with_capacity(child_manifest.arguments.len());
    for child_arg in child_manifest.arguments.iter() {
        let arg_path = format!("{path}.{}", child_arg.name);
        let compiled = match node.args.get(&child_arg.name) {
            Some(a) => compile_argument(type_name, a, &arg_path, lookup)?,
            // build_process_manifest で正規化した木には、子のすべての引数がある
            None => CompiledArgument::Expose(child_arg.name.clone()),
        };
        args.push((child_arg.name.clone(), compiled));
    }
    let manifest = child_manifest.clone().name(&child_manifest.type_name);
    Ok(CompiledNode {
        path: path.to_owned(),
        process: node.process.clone(),
        manifest,
        function,
        args,
        _factory: child,
    })
}

/// 引数の値・match の `then`・`default` を評価できる形にする
fn compile_argument<F>(
    type_name: &str,
    arg: &CompositeArgument,
    path: &str,
    lookup: &F,
) -> JuizResult<CompiledArgument>
where
    F: Fn(&str) -> Option<CompositeChildFactory>,
{
    Ok(match arg {
        CompositeArgument::Node(n) => {
            CompiledArgument::Node(Box::new(compile(type_name, n, path, lookup)?))
        }
        CompositeArgument::Const(v) => CompiledArgument::Const(v.clone()),
        CompositeArgument::Expose(spec) => CompiledArgument::Expose(spec.name.clone()),
        CompositeArgument::Match(m) => {
            CompiledArgument::Match(Box::new(compile_match(type_name, m, path, lookup)?))
        }
        CompositeArgument::Ref(name) => CompiledArgument::Ref(name.clone()),
    })
}

/// match を評価できる形にする。枝の名前は `on` の子の戻り値の型 (検査済みのレコードの union) から取る
fn compile_match<F>(
    type_name: &str,
    m: &CompositeMatch,
    path: &str,
    lookup: &F,
) -> JuizResult<CompiledMatch>
where
    F: Fn(&str) -> Option<CompositeChildFactory>,
{
    let on = compile(type_name, &m.on, &match_on_path(path), lookup)?;
    let branches = on
        .manifest
        .output_schema
        .as_ref()
        .and_then(|s| s.data_type().ok())
        .and_then(|t| {
            t.union_records()
                .map(|rs| rs.iter().map(|r| r.full_name()).collect::<HashSet<_>>())
        })
        .ok_or_else(|| {
            invalid(
                type_name,
                &match_on_path(path),
                format!(
                    "'on' of match must return a union of records ('{}')",
                    m.on.process
                ),
            )
        })?;
    let mut cases = Vec::with_capacity(m.cases.len());
    for c in m.cases.iter() {
        let case_path = match_case_path(path, &c.label());
        cases.push(CompiledCase {
            case: c.case.clone(),
            as_name: c.as_name.clone(),
            then: compile_argument(type_name, &c.then, &case_path, lookup)?,
        });
    }
    let default = match m.default.as_ref() {
        Some(d) => Some(compile_argument(
            type_name,
            d,
            &match_default_path(path),
            lookup,
        )?),
        None => None,
    };
    Ok(CompiledMatch {
        path: path.to_owned(),
        on,
        branches,
        cases,
        default,
    })
}

impl JuizObjectCoreHolder for CompositeProcessFactory {
    fn core(&self) -> &ObjectCore {
        &self.core
    }
}

impl JuizObject for CompositeProcessFactory {
    fn profile_full(&self) -> JuizResult<Value> {
        let mut v = self.core.profile_full()?;
        let arguments = self
            .manifest
            .arguments
            .iter()
            .map(|v| serde_json::to_value(v))
            .collect::<serde_json::Result<Vec<Value>>>()?;
        obj_merge_mut(
            &mut v,
            &jvalue!({
                "arguments": arguments,
                "language": self.manifest.language,
                "composition": serde_json::to_value(&self.manifest.composition)?,
            }),
        )?;
        Ok(v)
    }
}

impl ProcessFactory for CompositeProcessFactory {
    fn create_process(&self, manifest: &ProcessManifest) -> JuizResult<ProcessPtr> {
        log::trace!("CompositeProcessFactory::create_process(manifest={manifest}) called");
        let trace = manifest.trace;
        let mut instance_manifest = self.manifest.build_instance_manifest(manifest.clone())?;
        instance_manifest.language = self.manifest.language.clone();
        instance_manifest.factory = self.manifest.factory.clone();
        // memo は Composite のインスタンス単位 (仕様 §5.3)。Factory の値ではなくインスタンスの指定を使う
        instance_manifest.use_memo = manifest.use_memo;
        Ok(ProcessPtr::new(ProcessImpl::new_from_clousure_ref(
            instance_manifest,
            self.function(trace),
            Box::new(ConnectionFactoryImpl::new()),
        )?))
    }

    fn manifest(&self) -> JuizResult<ProcessManifest> {
        Ok(self.manifest.clone())
    }

    fn body(&self) -> JuizResult<Arc<ProcessBodyFunctionTrait>> {
        Ok(self.function(false))
    }
}
