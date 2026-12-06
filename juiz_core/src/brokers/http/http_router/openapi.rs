//! HTTP ブローカーの OpenAPI 定義を API の対応表から作る (issue #747)。
//!
//! 表 ([`crate::brokers::crud::api`]) の 1 行が、`/api/<class>/<function>` の 1 つの操作になる。
//!
//! - 方法: create は `post`、read は `get`、update は `patch`、delete は `delete`
//! - パラメータ: 表の `params` をクエリ (省略できる文字列) に。説明は `"名前" = "説明"` から
//! - 本体: create・update は JSON の本体を取る。説明は表の `body`、無ければ `args` から作る
//! - 応答: 200 の説明は表の `returns`。行の `///` は操作の説明
//!
//! HTTP にしか無いもの (生のバイト列を返す `container/model`、ETag・304、400・404 の意味) は
//! 今までどおり utoipa の `#[utoipa::path]` で書き ([`http_only_doc`])、表から作ったものを置き換える。
//! 値の型の参照 (Transformations・Container のモデル・Factory の引数) は、ここで作った定義に
//! [`super::openapi_with_types`] が後から書き足す。
use utoipa::OpenApi;

use crate::brokers::crud::api::{self, ApiSpec, CrudOp};
use crate::prelude::*;

/// HTTP の方法 (OpenAPI の小文字の名前)
pub(crate) fn http_method(op: CrudOp) -> &'static str {
    match op {
        CrudOp::Create => "post",
        CrudOp::Read => "get",
        CrudOp::Update => "patch",
        CrudOp::Delete => "delete",
    }
}

/// HTTP のパス
pub(crate) fn http_path(spec: &ApiSpec) -> String {
    format!("/api/{}/{}", spec.class, spec.function)
}

/// 表の `///` を 1 つの文にする (行頭の空白を取り、行を改行でつなぐ)
fn doc_text(doc: &str) -> String {
    doc.lines()
        .map(|l| l.strip_prefix(' ').unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// 本体の説明。表の `body` が無ければ `args` から `{"a", "b"}` の形で作る
fn body_description(spec: &ApiSpec) -> String {
    if let Some(b) = spec.body {
        return b.to_owned();
    }
    let named: Vec<String> = spec
        .args
        .iter()
        .filter(|a| **a != "*")
        .map(|a| format!("\"{a}\""))
        .collect();
    let all = spec.args.contains(&"*");
    match (named.is_empty(), all) {
        (true, true) => "呼び出しの引数 ({引数名: 値})".to_owned(),
        (false, true) => format!("{{{}, ほかの引数}}", named.join(", ")),
        _ => format!("{{{}}}", named.join(", ")),
    }
}

/// 表の 1 行の OpenAPI の操作
pub(crate) fn operation(spec: &ApiSpec) -> Value {
    let mut op = serde_json::Map::new();
    op.insert(
        "operationId".to_owned(),
        Value::String(format!("{}_{}", spec.class, spec.function)),
    );
    let doc = doc_text(spec.doc);
    if !doc.is_empty() {
        op.insert("description".to_owned(), Value::String(doc));
    }
    if !spec.params.is_empty() {
        let params: Vec<Value> = spec
            .params
            .iter()
            .map(|name| {
                let mut p = jvalue!({
                    "in": "query",
                    "name": name,
                    "required": false,
                    "schema": { "type": "string", "nullable": true },
                });
                if let Some(d) = spec.param_doc(name) {
                    p["description"] = Value::String(d.to_owned());
                }
                p
            })
            .collect();
        op.insert("parameters".to_owned(), Value::Array(params));
    }
    if matches!(spec.op, CrudOp::Create | CrudOp::Update) {
        op.insert(
            "requestBody".to_owned(),
            jvalue!({
                "description": body_description(spec),
                "content": { "application/json": { "schema": {} } },
                "required": true,
            }),
        );
    }
    op.insert(
        "responses".to_owned(),
        jvalue!({ "200": { "description": spec.returns } }),
    );
    op.insert(
        "tags".to_owned(),
        jvalue!([format!("universal.{}", spec.class)]),
    );
    Value::Object(op)
}

/// HTTP にしか無いものを utoipa で書いた定義。表から作ったものより先に置き、同じパス・方法は置き換える
fn http_only_doc() -> utoipa::openapi::OpenApi {
    let mut api = super::ApiDoc::openapi();
    api.merge(super::container::ApiDoc::openapi());
    api.merge(super::connection::ApiDoc::openapi());
    api
}

/// 値の型によらない OpenAPI 定義 (表から作った操作 + HTTP にしか無いもの)
pub fn static_openapi() -> Value {
    let mut api = serde_json::to_value(http_only_doc()).unwrap_or_else(|_| jvalue!({}));
    if !api["paths"].is_object() {
        api["paths"] = jvalue!({});
    }
    if let Some(paths) = api["paths"].as_object_mut() {
        for spec in api::ALL {
            let item = paths.entry(http_path(spec)).or_insert_with(|| jvalue!({}));
            if let Some(item) = item.as_object_mut() {
                item.entry(http_method(spec.op))
                    .or_insert_with(|| operation(spec));
            }
        }
    }
    super::connection::add_connection_schemas(&mut api);
    api
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn query_names(op: &Value) -> BTreeSet<String> {
        op["parameters"]
            .as_array()
            .map(|ps| {
                ps.iter()
                    .filter(|p| p["in"] == "query")
                    .filter_map(|p| p["name"].as_str().map(|s| s.to_owned()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn every_row_is_a_path() {
        let api = static_openapi();
        for spec in api::ALL {
            let op = &api["paths"][http_path(spec)][http_method(spec.op)];
            assert!(
                op.is_object(),
                "{} の {} が無い",
                http_path(spec),
                http_method(spec.op)
            );
            // utoipa で書いたものも含め、クエリは表のパラメータと同じ
            let expected: BTreeSet<String> = spec.params.iter().map(|s| (*s).to_owned()).collect();
            assert_eq!(query_names(op), expected, "{} のクエリ", http_path(spec));
            assert!(op["responses"]["200"].is_object());
        }
    }

    #[test]
    fn http_only_paths_are_rows() {
        // utoipa で書いたものは、表のどれかの行を置き換えるものだけ (表に無い口を書き足さない)
        let api = serde_json::to_value(http_only_doc()).unwrap();
        let rows: BTreeSet<(String, &str)> = api::ALL
            .iter()
            .map(|s| (http_path(s), http_method(s.op)))
            .collect();
        for (path, item) in api["paths"].as_object().unwrap() {
            for method in item.as_object().unwrap().keys() {
                assert!(
                    rows.contains(&(path.clone(), method.as_str())),
                    "{method} {path} は表に無い"
                );
            }
        }
    }

    #[test]
    fn operation_ids_are_unique() {
        let api = static_openapi();
        let mut seen = BTreeSet::new();
        for item in api["paths"].as_object().unwrap().values() {
            for op in item.as_object().unwrap().values() {
                let id = op["operationId"].as_str().unwrap().to_owned();
                assert!(seen.insert(id.clone()), "operationId {id} が重なる");
            }
        }
    }

    #[test]
    fn operation_from_row() {
        let op = operation(&api::TRANSFORM_PROFILE);
        assert_eq!(op["operationId"], "transform_profile");
        assert_eq!(op["parameters"][0]["name"], "identifier");
        assert_eq!(
            op["parameters"][0]["description"],
            "Transform の ID (transform://<始点>|<終点>)"
        );
        assert!(op.get("requestBody").is_none());

        let op = operation(&api::PROCESS_P_APPLY);
        assert_eq!(
            op["requestBody"]["description"],
            "{\"arg_name\", \"value\"}"
        );
        assert!(op["requestBody"]["content"]["application/json"].is_object());

        let op = operation(&api::PROCESS_CALL_PARTIAL);
        assert!(op["description"]
            .as_str()
            .unwrap()
            .starts_with("一部の引数だけで"));
    }
}
