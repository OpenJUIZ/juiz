use axum::{
    extract::{ConnectInfo, Multipart, Path, Query, State},
    http::{HeaderMap, Uri},
    response::IntoResponse,
    routing, Json, Router,
};
use juiz_sdk::anyhow;
use reqwest::StatusCode;
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use crate::brokers::crud_broker::CRUDBroker;
use crate::brokers::localize_identifier;
use crate::telemetry::{BrokerMethod, TraceContext};
use crate::{
    brokers::http::http_router::{multipart_parts_to_capsule_map, read_multipart, system, FullQuery},
    prelude::*,
};

use super::{full_query_to_map, json_output_wrap, json_output_wrap_create};
use utoipa::OpenApi;

#[utoipa::path(
    post,
    path = "/api/{class_name}/{function_name}",
    params(
        FullQuery,
    ),
    request_body = Value,
    responses(
        (status = 200, description = "Post object parameter", body = [String])
    ),
    tag = "universal.any",
)]
pub async fn object_post_handler(
    Path((class_name, function_name)): Path<(String, String)>,
    query: Query<FullQuery>, //, path_query: Query<PathQuery>,
    headers: HeaderMap,
    uri: Uri,
    remote_addr: ConnectInfo<SocketAddr>,
    State(crud_broker): State<Arc<Mutex<CRUDBroker>>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let map = full_query_to_map(&query);
    log::trace!("[POST] HTTPBroker/object_post_handler({class_name}, {function_name}, {body}, {map:?}) called");
    let remote = remote_trace_context(&headers);
    let v = tokio::task::spawn_blocking(move || {
        // ロックは dispatcher を取り出す間だけ握り、Process の実行中は外しておく (issue #356)
        let dispatcher = juiz_lock(&crud_broker).unwrap().dispatcher();
        let span = dispatcher.server_span(
            "http",
            BrokerMethod::Create,
            &class_name,
            &function_name,
            query.identifier.as_deref(),
            remote,
        );
        let result = (|| {
            dispatcher.create_class(
                class_name.as_str(),
                function_name.as_str(),
                construct_capsule_map(
                    // リクエストのボディ (マニフェストなど) を引数として渡す (issue #19)
                    body_to_capsule_map(body, &headers)?,
                    "CREATE",
                    class_name.as_str(),
                    function_name.as_str(),
                    query,
                    headers,
                    uri,
                    remote_addr,
                ),
            )
        })();
        span.record(&result);
        // 応答 (画像の PNG 化など) もワーカーの外で作る (issue #363)
        json_output_wrap_create(result)
    })
    .await;
    v.unwrap()
}

/// 要求のヘッダの `traceparent`・`tracestate` (docs/spec/telemetry.md §7.2)。
/// async の handler では読むだけにして、Process を動かす spawn_blocking の中で SERVER span の親にする (§7.6)
pub(super) fn remote_trace_context(headers: &HeaderMap) -> TraceContext {
    TraceContext::extract(|k| headers.get(k).and_then(|v| v.to_str().ok()))
}

fn body_to_capsule_map(body: Value, _headers: &HeaderMap) -> Result<CapsuleMap, anyhow::Error> {
    body.try_into()
}

/// リクエストがアクセスした住所 (host[:port]) を返す。
///
/// HTTP/1.1 は Host ヘッダに入る。HTTP/2 には Host ヘッダが無く `:authority` 疑似ヘッダで送られ、
/// hyper はそれをリクエストの URI の authority に入れるので、Host が無いときはそちらを使う (issue #361)。
pub(super) fn accessed_host(headers: &HeaderMap, uri: &Uri) -> Option<String> {
    headers
        .get(axum::http::header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(|h| h.to_owned())
        .or_else(|| uri.authority().map(|a| a.as_str().to_owned()))
}

fn construct_capsule_map(
    mut capsule_map: CapsuleMap,
    method_name: &str,
    class_name: &str,
    function_name: &str,
    query: Query<FullQuery>,
    headers: HeaderMap,
    uri: Uri,
    remote_addr: ConnectInfo<SocketAddr>,
) -> CapsuleMap {
    capsule_map.set_param("method_name", method_name);
    capsule_map.set_param("class_name", class_name);
    capsule_map.set_param("function_name", function_name);
    // アクセスされた住所 (host[:port])。HTTP/2 では Host ヘッダが無いので URI の authority を使う (issue #361)
    let accessed_host = accessed_host(&headers, &uri);
    let host = accessed_host.as_deref();
    match query.identifier.clone() {
        None => {}
        Some(v) => {
            capsule_map.set_param(
                "identifier",
                localize_identifier(v.as_str(), "http", host).as_str(),
            );
        }
    }
    match query.path.clone() {
        None => {}
        Some(v) => {
            capsule_map.set_param("path", v.as_str());
        }
    }
    match query.recursive.clone() {
        None => {}
        Some(v) => {
            capsule_map.set_param("recursive", v.as_str());
        }
    }
    match query.system_uuid.clone() {
        None => {}
        Some(v) => {
            capsule_map.set_param("system_uuid", v.as_str());
        }
    }
    match query.topic_name.clone() {
        None => {}
        Some(v) => {
            capsule_map.set_param("topic_name", v.as_str());
        }
    }
    match query.namespace.clone() {
        None => {}
        Some(v) => {
            capsule_map.set_param("namespace", v.as_str());
        }
    }
    if let Some(v) = query.via.clone() {
        capsule_map.set_param("via", v.as_str());
    }
    // ネーミングサービス (docs/spec/naming.md §9.4)
    if let Some(v) = query.name.clone() {
        capsule_map.set_param("name", v.as_str());
    }
    if let Some(v) = query.check.clone() {
        capsule_map.set_param("check", v.as_str());
    }
    if let Some(v) = query.lan.clone() {
        capsule_map.set_param("lan", v.as_str());
    }
    if let Some(v) = query.connected.clone() {
        capsule_map.set_param("connected", v.as_str());
    }
    // Transformations (issue #370)。reference は ID なら identifier と同じく自分を指す http の ID を core に直す
    if let Some(v) = query.reference.clone() {
        capsule_map.set_param(
            "reference",
            localize_identifier(v.as_str(), "http", host).as_str(),
        );
    }
    if let Some(v) = query.anchor.clone() {
        capsule_map.set_param(
            "anchor",
            localize_identifier(v.as_str(), "http", host).as_str(),
        );
    }
    // System をまたぐ Transform (transformations.md §19)。UUID・版番号などなので書き換えない
    for (k, v) in query.transformations_params() {
        capsule_map.set_param(k, v.as_str());
    }
    // println!("HEADER>>>> {headers:?}");
    if let Some(host) = host {
        capsule_map.set_param("accessed_broker_id", format!("http://{host}").as_str());
        capsule_map.set_param("accessed_broker_type", "http");
        capsule_map.set_param("accessed_broker_name", host);
    }
    let remote_addr_str = remote_addr.0.to_string().as_str().to_owned();
    capsule_map.set_param("remote_addr", remote_addr_str.as_str());

    if class_name == "system" && function_name == "add_mastersystem" {
        let _r = match capsule_map.get("profile") {
            Ok(capsule_ptr) => capsule_ptr.lock_modify_as_value(|v| {
                match v
                    .as_object_mut()
                    .unwrap()
                    .get_mut("subsystem")
                    .unwrap()
                    .as_object_mut()
                {
                    Some(obj) => {
                        let broker_name =
                            obj.get("broker_name").unwrap().as_str().unwrap().to_owned();
                        let broker_tokens = broker_name.split(":").collect::<Vec<&str>>();
                        let port_str = broker_tokens.get(1).unwrap();
                        let remote_tokens = remote_addr_str.split(":").collect::<Vec<&str>>();
                        let addr_str = (*remote_tokens.get(0).unwrap()).to_owned();

                        let new_broker_name = addr_str + ":" + port_str;
                        obj.insert("broker_name".to_owned(), jvalue!(new_broker_name));
                    }
                    None => todo!(),
                }
            }),
            Err(_) => todo!(),
        };
    }

    capsule_map
}

#[utoipa::path(
    patch,
    path = "/api/{class_name}/{function_name}",
    params(
        FullQuery
    ),
    request_body = Value,
    responses(
        (status = 200, description = "Get object parameter", body = [String])
    ),
    tag = "universal.any",
)]
pub async fn object_patch_handler(
    Path((class_name, function_name)): Path<(String, String)>,
    query: Query<FullQuery>,
    headers: HeaderMap,
    uri: Uri,
    // multipart: Multipart,
    remote_addr: ConnectInfo<SocketAddr>,
    State(crud_broker): State<Arc<Mutex<CRUDBroker>>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let map = full_query_to_map(&query);
    log::trace!("[PATCH] ({class_name}, {function_name}, {body}, {map:?})が呼ばれました");
    let remote = remote_trace_context(&headers);
    let v = tokio::task::spawn_blocking(move || {
        // ロックは dispatcher を取り出す間だけ握り、Process の実行中は外しておく (issue #356)
        let dispatcher = juiz_lock(&crud_broker).unwrap().dispatcher();
        let span = dispatcher.server_span(
            "http",
            BrokerMethod::Update,
            &class_name,
            &function_name,
            query.identifier.as_deref(),
            remote,
        );
        // container/set_model の値の誤り (ContainerModelInvalidError) は作成時と同じく 400
        // (docs/spec/container-model.md §11・§13.2、issue #389)
        let wrap = if class_name == "container" && function_name == "set_model" {
            json_output_wrap_create
        } else {
            json_output_wrap
        };
        let result = (|| {
            dispatcher.update_class(
                class_name.as_str(),
                function_name.as_str(),
                construct_capsule_map(
                    body_to_capsule_map(body, &headers)?,
                    "UPDATE",
                    class_name.as_str(),
                    function_name.as_str(),
                    query,
                    headers,
                    uri,
                    remote_addr,
                ),
            )
        })();
        span.record(&result);
        // 応答 (画像の PNG 化など) もワーカーの外で作る (issue #363)
        wrap(result)
    })
    .await;
    log::debug!("【patch】 Resultは{v:?}");
    v.unwrap()
}

#[utoipa::path(
    put,
    path = "/api/{class_name}/{function_name}",
    params(
        FullQuery
    ),
    request_body(content_type = "multipart/formdata", content = MultiPart),
    responses(
        (status = 200, description = "Get object parameter", body = [String])
    ),
    tag = "universal.any",
)]
pub async fn object_put_handler(
    Path((class_name, function_name)): Path<(String, String)>,
    query: Query<FullQuery>,
    headers: HeaderMap,
    uri: Uri,
    //multipart: Multipart,
    remote_addr: ConnectInfo<SocketAddr>,
    State(crud_broker): State<Arc<Mutex<CRUDBroker>>>,
    multipart: Multipart,
) -> impl IntoResponse {
    let map = full_query_to_map(&query);
    log::trace!("[PUT] ({class_name}, {function_name}, {map:?}, {multipart:?}) called");
    let remote = remote_trace_context(&headers);
    // 本文は読むだけにして、PNG の展開はワーカーの外で行う (issue #363)
    match read_multipart(multipart).await {
        Ok(parts) => {
            let v = tokio::task::spawn_blocking(move || {
                // ロックは dispatcher を取り出す間だけ握り、Process の実行中は外しておく (issue #356)
                let dispatcher = juiz_lock(&crud_broker).unwrap().dispatcher();
                let span = dispatcher.server_span(
                    "http",
                    BrokerMethod::Update,
                    &class_name,
                    &function_name,
                    query.identifier.as_deref(),
                    remote,
                );
                let capsule_map = match multipart_parts_to_capsule_map(parts) {
                    Ok(cm) => cm,
                    Err(e) => return e.into_response(),
                };
                let result = dispatcher.update_class(
                        class_name.as_str(),
                        function_name.as_str(),
                        construct_capsule_map(
                            capsule_map,
                            "UPDATE",
                            class_name.as_str(),
                            function_name.as_str(),
                            query,
                            headers,
                            uri,
                            remote_addr,
                        ),
                    );
                span.record(&result);
                // 応答 (画像の PNG 化など) もワーカーの外で作る (issue #363)
                json_output_wrap(result)
            })
            .await;
            v.unwrap()
        }
        Err(e) => e.into_response(),
    }
}

#[utoipa::path(
    get,
    path = "/api/{class_name}/{function_name}",
    //context_path = "{full_path}", 
    params(
        //FullQuery
        ("query" = FullQuery, Query, deprecated = false, description = ""),
        ("Host" = String, Header, deprecated = false, description = "")
    ),
    responses(
        (status = 200, description = "Get object parameter", body = [String])
    ),
    tag = "universal.any",
)]
pub async fn object_get_handler(
    Path((class_name, function_name)): Path<(String, String)>,
    query: Query<FullQuery>,
    headers: HeaderMap,
    uri: Uri,
    remote_addr: ConnectInfo<SocketAddr>,
    State(crud_broker): State<Arc<Mutex<CRUDBroker>>>,
) -> impl IntoResponse {
    //let host = "";
    let full_path = "";
    let map = full_query_to_map(&query);
    log::trace!(
        "[GET] ({class_name}, {function_name}, {map:?}, {full_path:?}, {headers:?}) called"
    );
    if class_name == "system" && function_name == "openapi.json" {
        return system::system_openapi_handler().into_response();
    } else {
        let remote = remote_trace_context(&headers);
        let v = tokio::task::spawn_blocking(move || {
            // ロックは dispatcher を取り出す間だけ握り、Process の実行中は外しておく (issue #356)
            let dispatcher = juiz_lock(&crud_broker).unwrap().dispatcher();
            let span = dispatcher.server_span(
                "http",
                BrokerMethod::Read,
                &class_name,
                &function_name,
                query.identifier.as_deref(),
                remote,
            );
            let result = dispatcher.read_class(
                class_name.as_str(),
                function_name.as_str(),
                construct_capsule_map(
                    CapsuleMap::new(),
                    "READ",
                    class_name.as_str(),
                    function_name.as_str(),
                    query,
                    headers,
                    uri,
                    remote_addr,
                ),
            );
            span.record(&result);
            // 応答 (画像の PNG 化など) もワーカーの外で作る (issue #363)
            json_output_wrap(result)
        })
        .await;
        return v.unwrap();
    }
}

#[utoipa::path(
    delete,
    path = "/api/{class_name}/{function_name}",
    params(
        FullQuery
    ),
    responses(
        (status = 200, description = "Delete object parameter", body = [String])
    ),
    tag = "universal.any"
)]
pub async fn object_delete_handler(
    Path((class_name, function_name)): Path<(String, String)>,
    query: Query<FullQuery>,
    headers: HeaderMap,
    uri: Uri,
    remote_addr: ConnectInfo<SocketAddr>,
    State(crud_broker): State<Arc<Mutex<CRUDBroker>>>,
) -> impl IntoResponse {
    let map = full_query_to_map(&query);
    log::trace!("HTTPBroker/object_delete_handler({class_name}, {map:?}) called");
    let remote = remote_trace_context(&headers);
    let v = tokio::task::spawn_blocking(move || {
        // ロックは dispatcher を取り出す間だけ握り、Process の実行中は外しておく (issue #356)
        let dispatcher = juiz_lock(&crud_broker).unwrap().dispatcher();
        let span = dispatcher.server_span(
            "http",
            BrokerMethod::Delete,
            &class_name,
            &function_name,
            query.identifier.as_deref(),
            remote,
        );
        let result = dispatcher.delete_class(
            class_name.as_str(),
            function_name.as_str(),
            construct_capsule_map(
                CapsuleMap::new(),
                "DELETE",
                class_name.as_str(),
                function_name.as_str(),
                query,
                headers,
                uri,
                remote_addr,
            ),
        );
        span.record(&result);
        // 応答 (画像の PNG 化など) もワーカーの外で作る (issue #363)
        json_output_wrap(result)
    })
    .await;
    v.unwrap()
}

pub fn object_router(crud_broker: Arc<Mutex<CRUDBroker>>) -> Router {
    Router::new()
        // モデルの中身は生のバイト列で返す (docs/spec/container-model.md §6.2)
        .route(
            "/container/model",
            routing::get(super::container::model_handler),
        )
        .route(
            "/:class_name/:function_name",
            routing::patch(object_patch_handler)
                .get(object_get_handler)
                .delete(object_delete_handler)
                .post(object_post_handler)
                .put(object_put_handler),
        )
        .with_state(Arc::clone(&crud_broker))
}

#[derive(OpenApi)]
#[openapi(
    paths(
        object_get_handler,
        object_patch_handler,
        object_delete_handler,
        object_post_handler,
        object_put_handler,
    ),
    components(schemas())
)]
#[allow(unused)]
pub struct ApiDoc;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessed_host_prefers_host_header() {
        let mut headers = HeaderMap::new();
        headers.insert("host", "localhost:8000".parse().unwrap());
        let uri: Uri = "http://127.0.0.1:9000/api/process/call".parse().unwrap();
        assert_eq!(
            accessed_host(&headers, &uri).as_deref(),
            Some("localhost:8000")
        );
    }

    #[test]
    fn accessed_host_falls_back_to_uri_authority_for_http2() {
        // HTTP/2 では Host ヘッダが無く、:authority が URI に入る (issue #361)
        let uri: Uri = "http://127.0.0.1:8000/api/process/call".parse().unwrap();
        assert_eq!(
            accessed_host(&HeaderMap::new(), &uri).as_deref(),
            Some("127.0.0.1:8000")
        );
    }

    #[test]
    fn accessed_host_is_none_without_host_and_authority() {
        let uri: Uri = "/api/process/call".parse().unwrap();
        assert_eq!(accessed_host(&HeaderMap::new(), &uri), None);
    }
}
