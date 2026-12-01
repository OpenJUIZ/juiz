//! match ノードの型の検査と結果の型 (仕様 docs/spec/composition.md §3.5.4、issue #720)
//!
//! juiz_sdk の `build_process_manifest` (定義の検査) と、juiz_core の型検査 (子の戻り値と親の引数の比較) の
//! 両方から使う。どれも定義時のエラーで、[`JuizError::CompositeManifestInvalidError`] にする。

use std::collections::{BTreeMap, HashSet};

use super::{
    match_case_path, match_default_path, match_on_path, CompositeArgument, CompositeCase,
    CompositeMatch, CompositeNode,
};
use crate::identifier::validate_name;
use crate::prelude::*;
use crate::types::{type_error, DataType, TypeSchema};
use anyhow::anyhow;

/// `as` で付けた名前 → その case のレコードの型。名前が見える範囲 (仕様 §3.5.3) を表す
pub type CompositeScope = BTreeMap<String, TypeSchema>;

/// 式 (match の `then`・`default`) の値の型
#[derive(Clone, Debug, PartialEq)]
pub enum ExprSchema {
    /// 型付きの値
    Typed(TypeSchema),
    /// 型なしの子 (`output_schema` を持たない子、型なしの match)
    Untyped,
    /// 定数。型を持たない (結果の型と照らし合わせるだけ)
    Const(Value),
}

/// match の型を決める道具。`lookup` は子の type_name から子の Factory の manifest を返す
pub struct CompositeTyping<'a, F> {
    type_name: &'a str,
    lookup: &'a F,
}

impl<'a, F> CompositeTyping<'a, F>
where
    F: Fn(&str) -> Option<ProcessManifest>,
{
    pub fn new(type_name: &'a str, lookup: &'a F) -> Self {
        Self { type_name, lookup }
    }

    fn error(&self, path: &str, message: String) -> anyhow::Error {
        anyhow!(JuizError::CompositeManifestInvalidError {
            type_name: self.type_name.to_owned(),
            path: path.to_owned(),
            message
        })
    }

    fn child(&self, node: &CompositeNode, path: &str) -> JuizResult<ProcessManifest> {
        (self.lookup)(&node.process).ok_or_else(|| {
            self.error(
                path,
                format!("child process '{}' is not found", node.process),
            )
        })
    }

    /// `on` の子の戻り値の型 (レコードの union)。型なし・union でなければエラー (仕様 §3.5.4 の 1)。
    /// `path` は match の位置
    pub fn on_union(&self, on: &CompositeNode, path: &str) -> JuizResult<DataType> {
        let on_path = match_on_path(path);
        let child = self.child(on, &on_path)?;
        let Some(schema) = child.output_schema.as_ref() else {
            return Err(self.error(
                &on_path,
                format!(
                    "'on' of match must return a union of records, but '{}' has no output type",
                    on.process
                ),
            ));
        };
        let t = schema.data_type().map_err(type_error)?;
        if t.union_records().is_none() {
            return Err(self.error(
                &on_path,
                format!(
                    "'on' of match must return a union of records, but '{}' returns {}",
                    on.process,
                    t.display_name()
                ),
            ));
        }
        Ok(t)
    }

    /// case の枝と `as` を検査し、その case の `then` の下で見える名前を返す (仕様 §3.5.3、§3.5.4 の 2・3)。
    /// `case_path` は `P[<完全名>]`
    pub fn case_scope(
        &self,
        union: &DataType,
        case: &CompositeCase,
        case_path: &str,
        scope: &CompositeScope,
    ) -> JuizResult<CompositeScope> {
        let record = match case.case.as_ref() {
            Some(name) => Some(union.union_branch(name).ok_or_else(|| {
                self.error(
                    case_path,
                    format!("case '{name}' is not a branch of {}", union.display_name()),
                )
            })?),
            None => {
                if !union.is_optional_union() {
                    return Err(self.error(
                        case_path,
                        format!(
                            "case null cannot be used because {} is not optional",
                            union.display_name()
                        ),
                    ));
                }
                None
            }
        };
        let Some(as_name) = case.as_name.as_ref() else {
            return Ok(scope.clone());
        };
        let Some(record) = record else {
            return Err(self.error(
                case_path,
                format!("'as' ({as_name}) cannot be given to case null"),
            ));
        };
        validate_name(as_name)
            .map_err(|e| self.error(case_path, format!("'as' name '{as_name}' is invalid: {e}")))?;
        if scope.contains_key(as_name) {
            return Err(self.error(
                case_path,
                format!("'as' name '{as_name}' is already used by an outer match (names are not shadowed)"),
            ));
        }
        let schema =
            TypeSchema::from_data_type(&DataType::Record(record.clone())).map_err(type_error)?;
        let mut inner = scope.clone();
        inner.insert(as_name.clone(), schema);
        Ok(inner)
    }

    /// 式の値の型。`path` は式の位置
    pub fn expr_schema(
        &self,
        expr: &CompositeArgument,
        path: &str,
        scope: &CompositeScope,
    ) -> JuizResult<ExprSchema> {
        Ok(match expr {
            CompositeArgument::Node(n) => match self.child(n, path)?.output_schema {
                Some(s) => ExprSchema::Typed(s),
                None => ExprSchema::Untyped,
            },
            CompositeArgument::Match(m) => match self.match_schema(m, path, scope)? {
                Some(s) => ExprSchema::Typed(s),
                None => ExprSchema::Untyped,
            },
            CompositeArgument::Ref(name) => ExprSchema::Typed(
                scope
                    .get(name)
                    .cloned()
                    .ok_or_else(|| self.error(path, format!("ref '{name}' is not visible here")))?,
            ),
            CompositeArgument::Const(v) => ExprSchema::Const(v.clone()),
            CompositeArgument::Expose(e) => {
                return Err(self.error(
                    path,
                    format!(
                        "'then' and 'default' of match must not be 'expose' (got expose '{}')",
                        e.name
                    ),
                ))
            }
        })
    }

    /// match を検査し、結果の型を返す (仕様 §3.5.4)。型なしなら `None`。`path` は match の位置
    pub fn match_schema(
        &self,
        m: &CompositeMatch,
        path: &str,
        scope: &CompositeScope,
    ) -> JuizResult<Option<TypeSchema>> {
        if m.cases.is_empty() {
            return Err(self.error(path, "'cases' of match must not be empty".to_owned()));
        }
        let union = self.on_union(&m.on, path)?;
        let mut seen: HashSet<Option<String>> = HashSet::new();
        let mut branches: Vec<(ExprSchema, String)> = Vec::new();
        for c in m.cases.iter() {
            let case_path = match_case_path(path, &c.label());
            let case_scope = self.case_scope(&union, c, &case_path, scope)?;
            if !seen.insert(c.case.clone()) {
                return Err(
                    self.error(&case_path, format!("case '{}' is written twice", c.label()))
                );
            }
            branches.push((
                self.expr_schema(&c.then, &case_path, &case_scope)?,
                case_path,
            ));
        }
        let covered_all = union
            .union_records()
            .unwrap_or_default()
            .iter()
            .all(|r| seen.contains(&Some(r.full_name())))
            && (!union.is_optional_union() || seen.contains(&None));
        if let Some(d) = m.default.as_ref() {
            let default_path = match_default_path(path);
            if covered_all {
                return Err(self.error(
                    &default_path,
                    format!(
                        "'default' is never used because all branches of {} are written in 'cases'",
                        union.display_name()
                    ),
                ));
            }
            branches.push((self.expr_schema(d, &default_path, scope)?, default_path));
        }
        let unmatched = !covered_all && m.default.is_none();
        self.result_schema(path, branches, unmatched)
    }

    /// 枝ごとの式の型から、match の結果の型を決める (仕様 §3.5.4 の 4・5)
    fn result_schema(
        &self,
        path: &str,
        branches: Vec<(ExprSchema, String)>,
        unmatched: bool,
    ) -> JuizResult<Option<TypeSchema>> {
        let mut base: Option<(DataType, TypeSchema, String)> = None;
        let mut nullable: Option<TypeSchema> = None;
        let mut consts: Vec<(Value, String)> = Vec::new();
        for (t, at) in branches.into_iter() {
            match t {
                // 型なしの子が 1 つでもあれば、結果は型なし (比較も const の検査もしない)
                ExprSchema::Untyped => return Ok(None),
                ExprSchema::Const(v) => consts.push((v, at)),
                ExprSchema::Typed(s) => {
                    let dt = s.data_type().map_err(type_error)?;
                    let (b, is_nullable) = strip_optional(dt);
                    let b_schema = TypeSchema::from_data_type(&b).map_err(type_error)?;
                    match base.as_ref() {
                        None => base = Some((b, b_schema, at)),
                        Some((_, first, first_at)) => {
                            if first.identifier() != b_schema.identifier() {
                                return Err(self.error(
                                    path,
                                    format!(
                                        "branches of match return different types: {} at {first_at} and {} at {at}",
                                        first.identifier(),
                                        b_schema.identifier()
                                    ),
                                ));
                            }
                        }
                    }
                    if is_nullable && nullable.is_none() {
                        nullable = Some(s);
                    }
                }
            }
        }
        // const だけなら型なし
        let Some((b, b_schema, _)) = base else {
            return Ok(None);
        };
        let mut const_null = false;
        for (v, at) in consts.iter() {
            if v.is_null() {
                const_null = true;
                continue;
            }
            if b == DataType::Image {
                continue;
            }
            crate::types::read_value(&b, v, "").map_err(|e| {
                self.error(
                    at,
                    format!(
                        "const value {v} does not match the result type {} of match: {}",
                        b.display_name(),
                        type_error(e)
                    ),
                )
            })?;
        }
        if b == DataType::Null {
            return Ok(Some(b_schema));
        }
        if !(unmatched || const_null || nullable.is_some()) {
            return Ok(Some(b_schema));
        }
        // どれかの then が T? なら、その型参照をそのまま使う (null の並びを保つ)
        if let Some(s) = nullable {
            return Ok(Some(s));
        }
        Ok(Some(
            TypeSchema::from_data_type(&DataType::optional(b)).map_err(type_error)?,
        ))
    }
}

/// `T?` と省略可能な union から null を外した型と、外したかどうか
fn strip_optional(t: DataType) -> (DataType, bool) {
    match t {
        DataType::Optional { inner, .. } => (*inner, true),
        t if t.is_optional_union() => (t.union_without_null(), true),
        t => (t, false),
    }
}
