//! core での型の扱い (データ型 Step 4、issue #193、仕様 docs/spec/datatype.md §19)
//!
//! - 型の登録所 [`TypeRegistry`] (`type/list`・`type/schema` で返す)
//! - 接続時・Topic の型検査 ([`check_connectable`]、Composition C8 #172 の定義時検査からも呼ぶ)
//! - 呼び出し時の検査 ([`check_call_arguments`]、conf の `option.type_check.on_call` で入れる)

pub mod openapi;

use std::collections::BTreeMap;

use juiz_sdk::{
    anyhow::anyhow,
    manifests::ProcessManifest,
    types::{type_error, Compatibility, DataType, TypeSchema},
};
use serde::{Deserialize, Serialize};

use crate::prelude::*;

/// 型の登録所の 1 件 (`type/list` の要素)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TypeEntry {
    /// `<完全名>@sha256:<64 桁>` (仕様 §5.2)
    pub identifier: String,
    /// 完全名
    pub name: String,
    pub fingerprint: String,
    /// 表示用の短い識別子 (`Pose2D@1a2b3c4d`)
    pub short_identifier: String,
    /// `record` か `enum`
    pub kind: String,
    /// この型を使っている Factory の型名 (名前順)
    pub used_by: Vec<String>,
}

/// 型の登録所。名前付き型 (record・enum) を識別子 (完全名 + 指紋) で持つ
///
/// 同じ完全名で指紋が違う型は別の型として並ぶ。予約名の `juiz.Any`・`juiz.Image` は載せない。
/// 遅延評価の codec (L3 #177) はここに足す。
#[derive(Clone, Debug, Default)]
pub struct TypeRegistry {
    entries: BTreeMap<String, (TypeSchema, Vec<String>)>,
}

impl TypeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 型参照の中の名前付き型 (入れ子も含む) を登録する。`user` は使っている側の名前 (Factory の型名など)
    pub fn add_schema(&mut self, schema: &TypeSchema, user: &str) -> JuizResult<()> {
        let data_type = schema.validate().map_err(type_error)?;
        let mut named = Vec::new();
        collect_named_types(&data_type, &mut named);
        for t in named {
            let s = TypeSchema::from_data_type(&t).map_err(type_error)?;
            let (_, users) = self
                .entries
                .entry(s.identifier())
                .or_insert_with(|| (s, Vec::new()));
            if !user.is_empty() && !users.iter().any(|u| u == user) {
                users.push(user.to_owned());
                users.sort();
            }
        }
        Ok(())
    }

    /// manifest の引数と戻り値の型を登録する。読めない型参照はログに出して飛ばす
    pub fn add_manifest(&mut self, manifest: &ProcessManifest) {
        let schemas = manifest
            .arguments
            .iter()
            .filter_map(|a| a.schema.as_ref())
            .chain(manifest.output_schema.iter());
        for s in schemas {
            if let Err(e) = self.add_schema(s, &manifest.type_name) {
                log::warn!(
                    "TypeRegistry: type {} of {} is skipped ({e})",
                    s.name,
                    manifest.type_name
                );
            }
        }
    }

    /// 登録しているすべての型 (識別子の順)
    pub fn list(&self) -> Vec<TypeEntry> {
        self.entries
            .iter()
            .map(|(id, (s, users))| TypeEntry {
                identifier: id.clone(),
                name: s.name.clone(),
                fingerprint: s.fingerprint.clone(),
                short_identifier: s.short_identifier(),
                kind: s
                    .avro
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                used_by: users.clone(),
            })
            .collect()
    }

    /// 型参照を探す。`identifier` は `<完全名>@sha256:…` か完全名だけ。
    /// 完全名だけで指紋の違う型が複数あればエラー
    pub fn schema(&self, identifier: &str) -> JuizResult<TypeSchema> {
        if let Some((s, _)) = self.entries.get(identifier) {
            return Ok(s.clone());
        }
        let found: Vec<&TypeSchema> = if identifier.contains('@') {
            Vec::new()
        } else {
            self.entries
                .values()
                .map(|(s, _)| s)
                .filter(|s| s.name == identifier)
                .collect()
        };
        match found.as_slice() {
            [s] => Ok((*s).clone()),
            [] => Err(anyhow!(JuizError::TypeNotFoundError {
                identifier: identifier.to_owned(),
                message: "not registered".to_owned(),
            })),
            many => Err(anyhow!(JuizError::TypeNotFoundError {
                identifier: identifier.to_owned(),
                message: format!(
                    "ambiguous. Specify one of: {}",
                    many.iter()
                        .map(|s| s.identifier())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            })),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub(crate) fn collect_named_types(t: &DataType, out: &mut Vec<DataType>) {
    match t {
        DataType::Array(inner) | DataType::Map(inner) => collect_named_types(inner, out),
        DataType::Optional { inner, .. } => collect_named_types(inner, out),
        DataType::Record(r) => {
            out.push(t.clone());
            for f in r.fields.iter() {
                collect_named_types(&f.data_type, out);
            }
        }
        DataType::Enum(_) => out.push(t.clone()),
        DataType::Union(branches) => {
            for b in branches.iter() {
                collect_named_types(b, out);
            }
        }
        _ => {}
    }
}

/// writer (出力側) と reader (引数側) の型参照を比べ、互換でなければ `TypeIncompatibleError` を返す (仕様 §7・§8)。
///
/// どちらかが型なしなら [`Compatibility::Untyped`] で、いつでもつながる。
/// 他の言語・ブローカーから届いた型参照も使うので、比べる前に `TypeSchema::validate` で検査する。
/// Composition C8 (#172) の定義時検査も、子の戻り値を writer、親の引数を reader にしてこれを呼ぶ。
pub fn check_connectable(
    writer: Option<&TypeSchema>,
    reader: Option<&TypeSchema>,
) -> JuizResult<Compatibility> {
    if let (Some(w), Some(r)) = (writer, reader) {
        w.validate().map_err(type_error)?;
        r.validate().map_err(type_error)?;
    }
    let c = juiz_sdk::types::compare_types(writer, reader).map_err(type_error)?;
    if let Compatibility::Incompatible { path, reason } = &c {
        return Err(anyhow!(JuizError::TypeIncompatibleError {
            writer: writer.map(|w| w.identifier()).unwrap_or_default(),
            reader: reader.map(|r| r.identifier()).unwrap_or_default(),
            path: path.clone(),
            reason: reason.clone(),
        }));
    }
    Ok(c)
}

/// Process の manifest から、引数 `arg_name` の型参照を取り出す (なければ型なし)。
/// profile しか無いときは `&profile` をそのまま渡せる (Deref で manifest になる)
pub fn argument_schema<'a>(
    manifest: &'a ProcessManifest,
    arg_name: &str,
) -> Option<&'a TypeSchema> {
    manifest
        .arguments
        .iter()
        .find(|a| a.name == arg_name)
        .and_then(|a| a.schema.as_ref())
}

/// 呼び出し時の検査を入れるか (conf の `option.type_check.on_call`、既定はオフ。仕様 §8)
pub fn type_check_on_call_enabled(system_manifest: &Value) -> bool {
    system_manifest
        .get("option")
        .and_then(|o| o.get("type_check"))
        .and_then(|t| t.get("on_call"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// 型付きの引数に渡す辞書の値を、引数の型と照らし合わせる (仕様 §4・§8 の呼び出し時)。
///
/// 値でないもの (画像、Rust のネイティブ値) と、型なしの引数・渡されていない引数は見ない。
pub fn check_argument_value(
    manifest: &ProcessManifest,
    arg_name: &str,
    value: &CapsulePtr,
) -> JuizResult<()> {
    let Some(schema) = argument_schema(manifest, arg_name) else {
        return Ok(());
    };
    if !value.is_value()? {
        return Ok(());
    }
    value.lock_as_value(|v| schema.check_value(v).map_err(type_error))?
}

/// `args` の各引数を [`check_argument_value`] で検査する
pub fn check_call_arguments(manifest: &ProcessManifest, args: &CapsuleMap) -> JuizResult<()> {
    for (name, value) in args.iter() {
        check_argument_value(manifest, name, value)?;
    }
    Ok(())
}

/// 型参照が省略可能 (`T?`、Avro の `["null", T]`、または `null` を含むレコードの union) か
/// (docs/spec/conditional-dataflow.md §2、datatype.md §3.5)。
/// 型なし (`None`)・`void` (`null`)・読めない型参照は省略可能でない
pub fn is_optional_schema(schema: Option<&TypeSchema>) -> bool {
    schema
        .and_then(|s| s.data_type().ok())
        .map(|t| matches!(t, DataType::Optional { .. }) || t.is_optional_union())
        .unwrap_or(false)
}

/// 接続 (push・pull・apply) の型検査で使う writer の型参照 (docs/spec/conditional-dataflow.md §4.7)。
///
/// 値なしは送られず短絡されるので、writer が `T?` なら `T` として、省略可能な union なら `null` の枝を除いて比べる
/// (datatype.md §7.2 の規則 7・10)。Topic・Composite の検査には使わない
pub fn connection_writer_schema(writer: Option<&TypeSchema>) -> Option<TypeSchema> {
    let w = writer?;
    match w.data_type() {
        Ok(DataType::Optional { inner, .. }) => TypeSchema::from_data_type(&inner)
            .ok()
            .or_else(|| Some(w.clone())),
        Ok(t) if t.is_optional_union() => TypeSchema::from_data_type(&t.union_without_null())
            .ok()
            .or_else(|| Some(w.clone())),
        _ => Some(w.clone()),
    }
}

/// 接続の `case` の型検査で使う writer の型参照 (docs/spec/conditional-dataflow.md §10.4)。
///
/// 上流の戻り値 `writer` がレコードの union (省略可能なものを含む) で、完全名 `case` の枝を持てば、
/// その枝のレコードを返す。型なし・union でない・枝がないときは `ConnectionCaseError`
pub fn case_writer_schema(writer: Option<&TypeSchema>, case: &str) -> JuizResult<TypeSchema> {
    let case_error = |reason: String| {
        anyhow!(JuizError::ConnectionCaseError {
            case: case.to_owned(),
            reason,
        })
    };
    let w = writer.ok_or_else(|| case_error("the source process has no output type".to_owned()))?;
    let t = w.data_type().map_err(type_error)?;
    if t.union_records().is_none() {
        return Err(case_error(format!(
            "the output type of the source process ({}) is not a union of records",
            t.display_name()
        )));
    }
    let record = t.union_branch(case).ok_or_else(|| {
        case_error(format!(
            "the output type of the source process ({}) has no branch named {case}",
            t.display_name()
        ))
    })?;
    TypeSchema::from_data_type(&DataType::Record(record.clone())).map_err(type_error)
}

/// manifest の型参照のうち、`avro` だけで `fingerprint` の無いもの (pyjuiz の `T | None`) に、
/// 表示名と指紋を avro から埋める (docs/spec/conditional-dataflow.md §8)。
///
/// 見るのは `output_schema` と `arguments[].schema`。avro が読めなければそのままにし、後の検査でエラーにする
pub fn complete_type_schemas(mut manifest: Value) -> Value {
    fn complete(schema: &mut Value) {
        let Some(obj) = schema.as_object() else {
            return;
        };
        if obj.contains_key("fingerprint") {
            return;
        }
        let Some(avro) = obj.get("avro") else {
            return;
        };
        if let Ok(full) = TypeSchema::from_avro(avro) {
            if let Ok(v) = serde_json::to_value(full) {
                *schema = v;
            }
        }
    }
    if let Some(s) = manifest.get_mut("output_schema") {
        complete(s);
    }
    if let Some(args) = manifest.get_mut("arguments").and_then(|a| a.as_array_mut()) {
        for arg in args.iter_mut() {
            if let Some(s) = arg.get_mut("schema") {
                complete(s);
            }
        }
    }
    manifest
}

/// Component の manifest の中の Process・Container・ContainerProcess の manifest に、[`complete_type_schemas`] を当てる
/// (Python の Component の `T | None`、#648)
pub fn complete_component_type_schemas(mut manifest: Value) -> Value {
    fn complete_all(list: Option<&mut Value>) {
        if let Some(items) = list.and_then(|l| l.as_array_mut()) {
            for item in items.iter_mut() {
                let mut done = complete_type_schemas(std::mem::take(item));
                complete_all(done.get_mut("processes"));
                *item = done;
            }
        }
    }
    complete_all(manifest.get_mut("processes"));
    complete_all(manifest.get_mut("containers"));
    manifest
}
