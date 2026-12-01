//! Composition (Composite Process / CompositeContainerProcess) の定義と manifest 生成 (issue #166)
//!
//! 仕様は `docs/spec/composition.md`。ここでは conf の `composites:` の 1 要素にあたる
//! [`CompositeManifest`] と、子の [`ProcessManifest`] 群から Composite の `ProcessManifest` を作る
//! [`CompositeManifest::build_process_manifest`] を持つ。評価 (本体関数の合成) は juiz_core 側で行う。
//!
//! match ノード (仕様 §3.5、条件付きデータフロー Step 6.1 #720) の型は [`CompositeMatch`]、
//! 型の検査と結果の型は [`CompositeTyping`] (juiz_core の型検査からも使う)。

use std::collections::{BTreeMap, HashSet};

mod typing;
pub use typing::{CompositeScope, CompositeTyping, ExprSchema};

use super::argument_manifest::{check_typed_argument, ArgumentManifest};
use super::argument_type::type_check;
use super::manifest_description::Description;
use crate::identifier::validate_name;
use crate::prelude::*;
use crate::types::{type_error, DataType, TypeSchema};
use anyhow::anyhow;
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};

/// CompositeContainer の Container の type_name
pub const COMPOSITE_CONTAINER_TYPE_NAME: &str = "composite_container";
/// Composite Process の factory 名
pub const COMPOSITE_PROCESS_FACTORY_NAME: &str = "composite_process_factory";
/// CompositeContainerProcess の factory 名
pub const COMPOSITE_CONTAINER_PROCESS_FACTORY_NAME: &str = "composite_container_process_factory";
/// 子の言語が混ざっているときの `language`
pub const MIXED_LANGUAGE: &str = "mixed";
/// 式の木の根の位置
pub const COMPOSITE_ROOT_PATH: &str = "body";

/// Composite の定義 (conf の `composites:` の 1 要素、仕様 §3.1)
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeManifest {
    pub type_name: String,
    #[serde(default)]
    pub description: Description,
    /// スロット名 → Container の type_name
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub containers: BTreeMap<String, String>,
    pub body: CompositeRoot,
}

/// manifest / profile に入れる Composition の情報 (仕様 §8.2)。`body` は正規化した木
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Composition {
    #[serde(default)]
    pub containers: BTreeMap<String, String>,
    pub body: CompositeRoot,
}

/// 式の木の根 (仕様 §3.1)。ノード (子の呼び出し) か match (§3.5)
#[derive(Clone, Debug, PartialEq)]
pub enum CompositeRoot {
    Node(CompositeNode),
    Match(CompositeMatch),
}

impl From<CompositeNode> for CompositeRoot {
    fn from(node: CompositeNode) -> Self {
        CompositeRoot::Node(node)
    }
}

impl From<CompositeMatch> for CompositeRoot {
    fn from(m: CompositeMatch) -> Self {
        CompositeRoot::Match(m)
    }
}

impl CompositeRoot {
    /// 根がノードならそのノード
    pub fn as_node(&self) -> Option<&CompositeNode> {
        match self {
            CompositeRoot::Node(n) => Some(n),
            CompositeRoot::Match(_) => None,
        }
    }

    /// 根が match ならその match
    pub fn as_match(&self) -> Option<&CompositeMatch> {
        match self {
            CompositeRoot::Match(m) => Some(m),
            CompositeRoot::Node(_) => None,
        }
    }

    /// 木の中で子に使っている Factory の type_name (match はすべての枝、重複を含む、評価順)
    pub fn child_processes(&self) -> Vec<&str> {
        let mut out = Vec::new();
        match self {
            CompositeRoot::Node(n) => n.collect_processes(&mut out),
            CompositeRoot::Match(m) => m.collect_processes(&mut out),
        }
        out
    }
}

impl Serialize for CompositeRoot {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            CompositeRoot::Node(node) => node.serialize(serializer),
            CompositeRoot::Match(m) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("match", m)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for CompositeRoot {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        match value.as_object() {
            Some(obj) if obj.contains_key("match") => {
                if obj.len() != 1 {
                    return Err(D::Error::custom(format!(
                        "'match' must not have other keys (got {value})"
                    )));
                }
                Ok(CompositeRoot::Match(
                    serde_json::from_value(obj.get("match").unwrap().clone())
                        .map_err(D::Error::custom)?,
                ))
            }
            Some(_) => Ok(CompositeRoot::Node(
                serde_json::from_value(value).map_err(D::Error::custom)?,
            )),
            None => Err(D::Error::custom(format!(
                "composite body must be a node ({{process, container, args}}) or {{match}} (got {value})"
            ))),
        }
    }
}

/// match ノード (仕様 §3.5)。`on` の値 (レコードの union) の枝ごとに、評価する式を選ぶ
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeMatch {
    /// 枝を見る値。子の式だけ
    pub on: CompositeNode,
    /// 枝ごとの式 (書いた順)
    pub cases: Vec<CompositeCase>,
    /// どの `case` にも当たらない枝のときの式。形は `then` と同じ
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_default"
    )]
    pub default: Option<CompositeArgument>,
}

/// match の `cases` の 1 要素 (仕様 §3.5.1)
#[derive(Clone, Debug, PartialEq)]
pub struct CompositeCase {
    /// 枝。レコードの完全名か `None` (`case: null`)
    pub case: Option<String>,
    /// 包みを外した中身に付ける名前 (`as`)
    pub as_name: Option<String>,
    /// この枝のときに評価する式。`process`・`match`・`const`・`ref` のどれか
    pub then: CompositeArgument,
}

impl CompositeCase {
    /// `case: <完全名>` の枝
    pub fn new(case: &str, then: CompositeArgument) -> Self {
        Self {
            case: Some(case.to_owned()),
            as_name: None,
            then,
        }
    }

    /// `case: null` の枝
    pub fn null(then: CompositeArgument) -> Self {
        Self {
            case: None,
            as_name: None,
            then,
        }
    }

    /// 中身に名前を付ける (`as`)
    pub fn as_name(mut self, name: &str) -> Self {
        self.as_name = Some(name.to_owned());
        self
    }

    /// 位置の書き方の `[<完全名>]` / `[null]` (仕様 §6)
    pub fn label(&self) -> String {
        self.case.clone().unwrap_or_else(|| "null".to_owned())
    }
}

impl CompositeMatch {
    pub fn new(on: CompositeNode) -> Self {
        Self {
            on,
            cases: Vec::new(),
            default: None,
        }
    }

    /// `case` を足す
    pub fn case(mut self, case: CompositeCase) -> Self {
        self.cases.push(case);
        self
    }

    /// `default` を付ける
    pub fn default(mut self, then: CompositeArgument) -> Self {
        self.default = Some(then);
        self
    }

    fn collect_processes<'a>(&'a self, out: &mut Vec<&'a str>) {
        self.on.collect_processes(out);
        for c in self.cases.iter() {
            c.then.collect_processes(out);
        }
        if let Some(d) = self.default.as_ref() {
            d.collect_processes(out);
        }
    }
}

/// match の `case` の位置 (`P[<完全名>]`、仕様 §6)
pub fn match_case_path(path: &str, label: &str) -> String {
    format!("{path}[{label}]")
}

/// match の `on` の位置 (`P.on`、仕様 §6)
pub fn match_on_path(path: &str) -> String {
    format!("{path}.on")
}

/// match の `default` の位置 (`P[default]`、仕様 §6)
pub fn match_default_path(path: &str) -> String {
    match_case_path(path, "default")
}

fn check_then<E: serde::de::Error>(then: &CompositeArgument) -> Result<(), E> {
    if let CompositeArgument::Expose(_) = then {
        return Err(E::custom(
            "'then' and 'default' of match must be one of 'process', 'match', 'const' or 'ref' ('expose' cannot be used)",
        ));
    }
    Ok(())
}

fn deserialize_default<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<CompositeArgument>, D::Error> {
    let then = CompositeArgument::deserialize(deserializer)?;
    check_then::<D::Error>(&then)?;
    Ok(Some(then))
}

impl Serialize for CompositeCase {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let n = if self.as_name.is_some() { 3 } else { 2 };
        let mut m = serializer.serialize_map(Some(n))?;
        m.serialize_entry("case", &self.case)?;
        if let Some(a) = self.as_name.as_ref() {
            m.serialize_entry("as", a)?;
        }
        m.serialize_entry("then", &self.then)?;
        m.end()
    }
}

impl<'de> Deserialize<'de> for CompositeCase {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let Some(obj) = value.as_object() else {
            return Err(D::Error::custom(format!(
                "an element of 'cases' must be an object {{case, as, then}} (got {value})"
            )));
        };
        if let Some(k) = obj
            .keys()
            .find(|k| !["case", "as", "then"].contains(&k.as_str()))
        {
            return Err(D::Error::custom(format!(
                "unknown key '{k}' in an element of 'cases' (expected 'case', 'as' or 'then')"
            )));
        }
        let case = match obj.get("case") {
            None => return Err(D::Error::custom(format!("'case' is required in {value}"))),
            Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(v) => {
                return Err(D::Error::custom(format!(
                    "'case' must be a full name of a record or null (got {v})"
                )))
            }
        };
        let as_name = match obj.get("as") {
            None => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(v) => return Err(D::Error::custom(format!("'as' must be a string (got {v})"))),
        };
        let then: CompositeArgument = match obj.get("then") {
            None => return Err(D::Error::custom(format!("'then' is required in {value}"))),
            Some(v) => serde_json::from_value(v.clone()).map_err(D::Error::custom)?,
        };
        check_then::<D::Error>(&then)?;
        Ok(CompositeCase {
            case,
            as_name,
            then,
        })
    }
}

/// 式の木のノード (子の呼び出し、仕様 §3.2)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeNode {
    /// 子の Factory の type_name
    pub process: String,
    /// 子が ContainerProcess のときに使うスロット名
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// 子の引数名 → 引数の値
    #[serde(default)]
    pub args: BTreeMap<String, CompositeArgument>,
}

/// ノードの引数の値。conf では `process` / `const` / `expose` / `match` / `ref` のどれか 1 つのキーを持つオブジェクト。
/// match の `then`・`default` にも使う (`expose` は書けない)
#[derive(Clone, Debug, PartialEq)]
pub enum CompositeArgument {
    /// 子の式。その戻り値を渡す
    Node(Box<CompositeNode>),
    /// 定数で拘束する (公開しない)
    Const(Value),
    /// Composite の引数として公開する
    Expose(ExposeSpec),
    /// 枝ごとに選んだ式の値を渡す (仕様 §3.5)
    Match(Box<CompositeMatch>),
    /// match の `as` で付けた名前の値 (包みを外した中身) を渡す (仕様 §3.5.3)
    Ref(String),
}

impl CompositeArgument {
    fn collect_processes<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            CompositeArgument::Node(n) => n.collect_processes(out),
            CompositeArgument::Match(m) => m.collect_processes(out),
            _ => {}
        }
    }
}

/// `expose` の中身。文字列 (公開名だけ) か `{ name, default, description }`
#[derive(Clone, Debug, PartialEq)]
pub struct ExposeSpec {
    pub name: String,
    pub default: Option<Value>,
    pub description: Option<String>,
}

impl ExposeSpec {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            default: None,
            description: None,
        }
    }

    pub fn default(mut self, default: Value) -> Self {
        self.default = Some(default);
        self
    }

    pub fn description(mut self, description: &str) -> Self {
        self.description = Some(description.to_owned());
        self
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExposeObject {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

impl Serialize for ExposeSpec {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.default.is_none() && self.description.is_none() {
            serializer.serialize_str(&self.name)
        } else {
            ExposeObject {
                name: self.name.clone(),
                default: self.default.clone(),
                description: self.description.clone(),
            }
            .serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for ExposeSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(name) => Ok(ExposeSpec::new(&name)),
            v @ Value::Object(_) => {
                let o: ExposeObject = serde_json::from_value(v).map_err(D::Error::custom)?;
                Ok(ExposeSpec {
                    name: o.name,
                    default: o.default,
                    description: o.description,
                })
            }
            v => Err(D::Error::custom(format!(
                "expose must be a string or {{name, default, description}} (got {v})"
            ))),
        }
    }
}

impl Serialize for CompositeArgument {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            CompositeArgument::Node(node) => node.serialize(serializer),
            CompositeArgument::Const(v) => {
                let mut m = serializer.serialize_map(Some(1))?;
                m.serialize_entry("const", v)?;
                m.end()
            }
            CompositeArgument::Expose(e) => {
                let mut m = serializer.serialize_map(Some(1))?;
                m.serialize_entry("expose", e)?;
                m.end()
            }
            CompositeArgument::Match(x) => {
                let mut m = serializer.serialize_map(Some(1))?;
                m.serialize_entry("match", x)?;
                m.end()
            }
            CompositeArgument::Ref(name) => {
                let mut m = serializer.serialize_map(Some(1))?;
                m.serialize_entry("ref", name)?;
                m.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for CompositeArgument {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let Some(obj) = value.as_object() else {
            return Err(D::Error::custom(format!(
                "composite argument must be an object with one of 'process', 'const', 'expose', 'match' or 'ref' (got {value})"
            )));
        };
        let kinds: Vec<&str> = ["process", "const", "expose", "match", "ref"]
            .into_iter()
            .filter(|k| obj.contains_key(*k))
            .collect();
        if kinds.len() != 1 {
            return Err(D::Error::custom(format!(
                "composite argument must have exactly one of 'process', 'const', 'expose', 'match' or 'ref' (got {value})"
            )));
        }
        match kinds[0] {
            "process" => Ok(CompositeArgument::Node(Box::new(
                serde_json::from_value(value).map_err(D::Error::custom)?,
            ))),
            kind => {
                if obj.len() != 1 {
                    return Err(D::Error::custom(format!(
                        "composite argument '{kind}' must not have other keys (got {value})"
                    )));
                }
                let inner = obj.get(kind).unwrap().clone();
                match kind {
                    "const" => Ok(CompositeArgument::Const(inner)),
                    "match" => Ok(CompositeArgument::Match(Box::new(
                        serde_json::from_value(inner).map_err(D::Error::custom)?,
                    ))),
                    "ref" => match inner {
                        Value::String(name) => Ok(CompositeArgument::Ref(name)),
                        v => Err(D::Error::custom(format!(
                            "'ref' must be a name given by 'as' (got {v})"
                        ))),
                    },
                    _ => Ok(CompositeArgument::Expose(
                        serde_json::from_value(inner).map_err(D::Error::custom)?,
                    )),
                }
            }
        }
    }
}

impl CompositeNode {
    pub fn new(process: &str) -> Self {
        Self {
            process: process.to_owned(),
            container: None,
            args: BTreeMap::new(),
        }
    }

    pub fn container(mut self, slot: &str) -> Self {
        self.container = Some(slot.to_owned());
        self
    }

    pub fn arg(mut self, name: &str, arg: CompositeArgument) -> Self {
        self.args.insert(name.to_owned(), arg);
        self
    }

    pub fn arg_node(self, name: &str, node: CompositeNode) -> Self {
        self.arg(name, CompositeArgument::Node(Box::new(node)))
    }

    pub fn arg_const(self, name: &str, value: Value) -> Self {
        self.arg(name, CompositeArgument::Const(value))
    }

    pub fn arg_expose(self, name: &str, expose: ExposeSpec) -> Self {
        self.arg(name, CompositeArgument::Expose(expose))
    }

    pub fn arg_match(self, name: &str, m: CompositeMatch) -> Self {
        self.arg(name, CompositeArgument::Match(Box::new(m)))
    }

    pub fn arg_ref(self, name: &str, ref_name: &str) -> Self {
        self.arg(name, CompositeArgument::Ref(ref_name.to_owned()))
    }

    fn collect_processes<'a>(&'a self, out: &mut Vec<&'a str>) {
        out.push(&self.process);
        for a in self.args.values() {
            a.collect_processes(out);
        }
    }
}

impl CompositeManifest {
    pub fn new(type_name: &str, body: impl Into<CompositeRoot>) -> Self {
        Self {
            type_name: type_name.to_owned(),
            description: Description::default(),
            containers: BTreeMap::new(),
            body: body.into(),
        }
    }

    pub fn description(mut self, description: &str) -> Self {
        self.description = description.into();
        self
    }

    /// スロットを宣言する (スロット名 → Container の type_name)
    pub fn add_container(mut self, slot: &str, container_type_name: &str) -> Self {
        self.containers
            .insert(slot.to_owned(), container_type_name.to_owned());
        self
    }

    /// スロットを持つ (CompositeContainerProcess の型になる) なら true
    pub fn has_containers(&self) -> bool {
        !self.containers.is_empty()
    }

    /// 子の manifest から Composite の `ProcessManifest` (Factory の manifest) を作る (仕様 §3.2, §4, §8.2)
    ///
    /// `lookup` は子の type_name から、同じ juiz プロセスに登録された子の Factory の manifest を返す。
    /// 見つからなければ `None` を返す (先に定義した Composite だけを返せば循環は作れない)。
    ///
    /// 定義の規則違反は [`JuizError::CompositeManifestInvalidError`] で、ノードの位置 (`body.img.img` など) を付けて返す。
    pub fn build_process_manifest<F>(&self, lookup: F) -> JuizResult<ProcessManifest>
    where
        F: Fn(&str) -> Option<ProcessManifest>,
    {
        if self.type_name.is_empty() {
            return Err(self.error("", "type_name must not be empty".to_owned()));
        }
        for slot in self.containers.keys() {
            validate_name(slot).map_err(|e| {
                self.error("", format!("container slot name '{slot}' is invalid: {e}"))
            })?;
        }
        let mut builder = Builder {
            composite: self,
            lookup: &lookup,
            exposed: Vec::new(),
            used_slots: HashSet::new(),
            languages: Vec::new(),
        };
        let scope = CompositeScope::new();
        let (body, outputs, output_schema) = match &self.body {
            CompositeRoot::Node(node) => {
                let (body, root) = builder.visit(node, COMPOSITE_ROOT_PATH, &scope)?;
                (CompositeRoot::Node(body), root.outputs, root.output_schema)
            }
            // 根が match なら outputs は付けず、型は match の結果の型 (仕様 §3.5.4 の 6、§8.2)
            CompositeRoot::Match(m) => {
                let (body, schema) = builder.visit_match(m, COMPOSITE_ROOT_PATH, &scope)?;
                (CompositeRoot::Match(body), None, schema)
            }
        };
        for slot in self.containers.keys() {
            if !builder.used_slots.contains(slot) {
                return Err(self.error(
                    "",
                    format!("container slot '{slot}' is declared but not used"),
                ));
            }
        }

        let language = match builder.languages.first() {
            Some(first) if builder.languages.iter().all(|l| l == first) => first.clone(),
            _ => MIXED_LANGUAGE.to_owned(),
        };
        let factory = if self.has_containers() {
            COMPOSITE_CONTAINER_PROCESS_FACTORY_NAME
        } else {
            COMPOSITE_PROCESS_FACTORY_NAME
        };
        let mut manifest = ProcessManifest::new(&self.type_name)
            .description(self.description.as_str())
            .language(&language)
            .factory(factory)
            .set_outputs(outputs);
        // 子の戻り値と親の引数の型の比較 (C8 #172) は juiz_core の check_connectable で行う。
        // ここでは子の型参照を引き継ぎ、const と expose の default を型と照らし合わせる (datatype.md §8)
        manifest.output_schema = output_schema;
        if self.has_containers() {
            manifest = manifest.container_type(Some(COMPOSITE_CONTAINER_TYPE_NAME.to_owned()));
        }
        for e in builder.exposed.into_iter() {
            manifest = manifest.add_arg(e.arg);
        }
        manifest.composition = Some(Composition {
            containers: self.containers.clone(),
            body,
        });
        Ok(manifest)
    }

    fn error(&self, path: &str, message: String) -> anyhow::Error {
        anyhow!(JuizError::CompositeManifestInvalidError {
            type_name: self.type_name.clone(),
            path: path.to_owned(),
            message
        })
    }
}

/// 公開した引数 1 つ分
struct Exposed {
    arg: ArgumentManifest,
    /// 最初に出てきたノードの位置と子の type_name (エラーメッセージ用)
    first_at: String,
    explicit_default: bool,
    explicit_description: bool,
}

struct Builder<'a, F> {
    composite: &'a CompositeManifest,
    lookup: &'a F,
    exposed: Vec<Exposed>,
    used_slots: HashSet<String>,
    languages: Vec<String>,
}

impl<'a, F> Builder<'a, F>
where
    F: Fn(&str) -> Option<ProcessManifest>,
{
    /// ノードを評価順 (子の arguments の宣言順、深さ優先) にたどり、正規化したノードと子の manifest を返す
    fn visit(
        &mut self,
        node: &CompositeNode,
        path: &str,
        scope: &CompositeScope,
    ) -> JuizResult<(CompositeNode, ProcessManifest)> {
        let composite = self.composite;
        let err = |message: String| composite.error(path, message);
        if node.process == self.composite.type_name {
            return Err(err(format!(
                "composite '{}' must not refer to itself",
                node.process
            )));
        }
        let child = (self.lookup)(&node.process).ok_or_else(|| {
            err(format!(
                "child process '{}' is not found (only factories in this juiz process and composites defined earlier can be used)",
                node.process
            ))
        })?;
        if let Some(c) = child.composition.as_ref() {
            if !c.containers.is_empty() {
                return Err(err(format!(
                    "child '{}' is a composite with container slots, which cannot be nested",
                    node.process
                )));
            }
        }

        match (child.container_type.as_ref(), node.container.as_ref()) {
            (Some(child_container_type), Some(slot)) => {
                let slot_type = self.composite.containers.get(slot).ok_or_else(|| {
                    err(format!(
                        "container slot '{slot}' is not declared in 'containers'"
                    ))
                })?;
                if slot_type != child_container_type {
                    return Err(err(format!(
                        "container slot '{slot}' is '{slot_type}' but child '{}' needs '{child_container_type}'",
                        node.process
                    )));
                }
                self.used_slots.insert(slot.clone());
            }
            (Some(child_container_type), None) => {
                return Err(err(format!(
                    "child '{}' is a container process ('{child_container_type}'), so 'container' (slot name) is required",
                    node.process
                )));
            }
            (None, Some(_)) => {
                return Err(err(format!(
                    "child '{}' is not a container process, so 'container' must not be given",
                    node.process
                )));
            }
            (None, None) => {}
        }

        for name in node.args.keys() {
            if !child.arguments.iter().any(|a| &a.name == name) {
                return Err(err(format!(
                    "child '{}' does not have argument '{name}'",
                    node.process
                )));
            }
        }

        self.languages.push(child.language.clone());
        let mut args = BTreeMap::new();
        for child_arg in child.arguments.iter() {
            let arg_path = format!("{path}.{}", child_arg.name);
            let normalized = match node.args.get(&child_arg.name) {
                None => {
                    let spec = ExposeSpec::new(&child_arg.name);
                    self.expose(&spec, child_arg, path, &node.process)?;
                    CompositeArgument::Expose(spec)
                }
                Some(CompositeArgument::Node(n)) => {
                    let (n, _) = self.visit(n, &arg_path, scope)?;
                    CompositeArgument::Node(Box::new(n))
                }
                // 結果の型と引数の型の比較は juiz_core の check_connectable で行う
                Some(CompositeArgument::Match(m)) => {
                    let (m, _) = self.visit_match(m, &arg_path, scope)?;
                    CompositeArgument::Match(Box::new(m))
                }
                Some(CompositeArgument::Ref(name)) => {
                    self.check_ref(name, &arg_path, scope)?;
                    CompositeArgument::Ref(name.clone())
                }
                Some(CompositeArgument::Const(v)) => {
                    type_check(&child_arg.type_name, v).map_err(|_| {
                        err(format!(
                            "const value {v} for argument '{}' does not match type {}",
                            child_arg.name, child_arg.type_name
                        ))
                    })?;
                    check_const_schema(child_arg, v).map_err(|e| {
                        err(format!(
                            "const value {v} for argument '{}' does not match type {}: {e}",
                            child_arg.name,
                            schema_name(child_arg.schema.as_ref())
                        ))
                    })?;
                    CompositeArgument::Const(v.clone())
                }
                Some(CompositeArgument::Expose(spec)) => {
                    self.expose(spec, child_arg, path, &node.process)?;
                    CompositeArgument::Expose(spec.clone())
                }
            };
            args.insert(child_arg.name.clone(), normalized);
        }
        Ok((
            CompositeNode {
                process: node.process.clone(),
                container: node.container.clone(),
                args,
            },
            child,
        ))
    }

    /// match を `on`、`cases` の順、`default` の順にたどり (仕様 §4 の 8)、正規化した match と結果の型を返す
    fn visit_match(
        &mut self,
        m: &CompositeMatch,
        path: &str,
        scope: &CompositeScope,
    ) -> JuizResult<(CompositeMatch, Option<TypeSchema>)> {
        let composite = self.composite;
        if m.cases.is_empty() {
            return Err(composite.error(path, "'cases' of match must not be empty".to_owned()));
        }
        let typing = CompositeTyping::new(&composite.type_name, self.lookup);
        let (on, _) = self.visit(&m.on, &match_on_path(path), scope)?;
        let union = typing.on_union(&on, path)?;
        let mut cases = Vec::with_capacity(m.cases.len());
        for c in m.cases.iter() {
            let case_path = match_case_path(path, &c.label());
            let case_scope = typing.case_scope(&union, c, &case_path, scope)?;
            let then = self.visit_then(&c.then, &case_path, &case_scope)?;
            cases.push(CompositeCase {
                case: c.case.clone(),
                as_name: c.as_name.clone(),
                then,
            });
        }
        let default = match m.default.as_ref() {
            Some(d) => Some(self.visit_then(d, &match_default_path(path), scope)?),
            None => None,
        };
        let normalized = CompositeMatch { on, cases, default };
        let schema = typing.match_schema(&normalized, path, scope)?;
        Ok((normalized, schema))
    }

    /// match の `then`・`default` の式をたどる。`expose` は書けない (仕様 §3.5.1)
    fn visit_then(
        &mut self,
        then: &CompositeArgument,
        path: &str,
        scope: &CompositeScope,
    ) -> JuizResult<CompositeArgument> {
        Ok(match then {
            CompositeArgument::Node(n) => {
                CompositeArgument::Node(Box::new(self.visit(n, path, scope)?.0))
            }
            CompositeArgument::Match(m) => {
                CompositeArgument::Match(Box::new(self.visit_match(m, path, scope)?.0))
            }
            // 結果の型と照らし合わせるのは CompositeTyping::match_schema
            CompositeArgument::Const(v) => CompositeArgument::Const(v.clone()),
            CompositeArgument::Ref(name) => {
                self.check_ref(name, path, scope)?;
                CompositeArgument::Ref(name.clone())
            }
            CompositeArgument::Expose(e) => {
                return Err(self.composite.error(
                    path,
                    format!(
                        "'then' and 'default' of match must not be 'expose' (got expose '{}')",
                        e.name
                    ),
                ))
            }
        })
    }

    /// `ref` の名前が見えるか (仕様 §3.5.3)
    fn check_ref(&self, name: &str, path: &str, scope: &CompositeScope) -> JuizResult<()> {
        if !scope.contains_key(name) {
            return Err(self.composite.error(
                path,
                format!(
                    "ref '{name}' is not visible here (a name given by 'as' can be used only under 'then' of that case)"
                ),
            ));
        }
        Ok(())
    }

    /// 子の引数を公開名で公開する (仕様 §4)
    fn expose(
        &mut self,
        spec: &ExposeSpec,
        child_arg: &ArgumentManifest,
        path: &str,
        child_type_name: &str,
    ) -> JuizResult<()> {
        let composite = self.composite;
        let err = |message: String| composite.error(path, message);
        validate_name(&spec.name).map_err(|e| {
            err(format!(
                "exposed name '{}' for argument '{}' is invalid: {e}",
                spec.name, child_arg.name
            ))
        })?;
        if let Some(d) = spec.default.as_ref() {
            type_check(&child_arg.type_name, d).map_err(|_| {
                err(format!(
                    "default value {d} of exposed argument '{}' does not match type {}",
                    spec.name, child_arg.type_name
                ))
            })?;
        }
        if let (Some(d), Some(schema)) = (spec.default.as_ref(), child_arg.schema.as_ref()) {
            let data_type = schema.validate().map_err(type_error)?;
            check_typed_argument(&spec.name, &data_type, d).map_err(|e| {
                err(format!(
                    "default value {d} of exposed argument '{}' does not match type {}: {e}",
                    spec.name, schema.name
                ))
            })?;
        }
        let here = format!("{path} ({child_type_name})");
        if let Some(e) = self.exposed.iter_mut().find(|e| e.arg.name == spec.name) {
            // 1 つの公開引数の値を型の違う子の引数に渡すことになるので、型付きどうしは同じ型に限る
            match (e.arg.schema.as_ref(), child_arg.schema.as_ref()) {
                (Some(a), Some(b)) if a.identifier() != b.identifier() => {
                    return Err(self.composite.error(
                        path,
                        format!(
                            "exposed argument '{}' collides: {} has type {} but {} has type {}. Give one of them another name with 'expose'",
                            spec.name, e.first_at, a.identifier(), here, b.identifier()
                        ),
                    ));
                }
                // 先に出てきた方が型なしなら、型付きの方の型を公開引数の型にする
                (None, Some(b)) => e.arg.schema = Some(b.clone()),
                _ => {}
            }
            if e.arg.type_name != child_arg.type_name {
                return Err(self.composite.error(
                    path,
                    format!(
                        "exposed argument '{}' collides: {} has type {} but {} has type {}. Give one of them another name with 'expose'",
                        spec.name, e.first_at, e.arg.type_name, here, child_arg.type_name
                    ),
                ));
            }
            if let Some(d) = spec.default.as_ref() {
                if e.explicit_default && &e.arg.default != d {
                    return Err(self.composite.error(
                        path,
                        format!(
                            "exposed argument '{}' has different defaults ({} at {}, {} at {})",
                            spec.name, e.arg.default, e.first_at, d, here
                        ),
                    ));
                }
                e.arg.default = d.clone();
                e.explicit_default = true;
            }
            if let Some(desc) = spec.description.as_ref() {
                if e.explicit_description && e.arg.description.as_str() != desc {
                    return Err(self.composite.error(
                        path,
                        format!(
                            "exposed argument '{}' has different descriptions (at {} and {})",
                            spec.name, e.first_at, here
                        ),
                    ));
                }
                e.arg.description = desc.as_str().into();
                e.explicit_description = true;
            }
            return Ok(());
        }
        let description = match spec.description.as_ref() {
            Some(d) => d.as_str().into(),
            None => child_arg.description.clone(),
        };
        let mut arg = ArgumentManifest::new(
            child_arg.type_name.clone(),
            &spec.name,
            description,
            spec.default.clone().unwrap_or(child_arg.default.clone()),
        );
        arg.schema = child_arg.schema.clone();
        self.exposed.push(Exposed {
            arg,
            first_at: here,
            explicit_default: spec.default.is_some(),
            explicit_description: spec.description.is_some(),
        });
        Ok(())
    }
}

/// 型付きの引数への `const` を型と照らし合わせる (datatype.md §4・§8)。
///
/// `const` は既定値ではなく渡す値そのものなので、`null` も検査する (省略可能な型でなければエラー)。
/// image は辞書の外の値なので検査しない。
fn check_const_schema(child_arg: &ArgumentManifest, value: &Value) -> JuizResult<()> {
    let Some(schema) = child_arg.schema.as_ref() else {
        return Ok(());
    };
    let data_type = schema.validate().map_err(type_error)?;
    if data_type == DataType::Image {
        return Ok(());
    }
    crate::types::read_value(&data_type, value, &child_arg.name)
        .map(|_| ())
        .map_err(type_error)
}

/// エラーメッセージ用の型の名前 (型なしは `any`)
fn schema_name(schema: Option<&TypeSchema>) -> String {
    schema
        .map(|s| s.name.clone())
        .unwrap_or_else(|| "any".to_owned())
}
