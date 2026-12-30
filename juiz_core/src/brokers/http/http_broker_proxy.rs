use std::{
    collections::HashMap,
    io::Read,
    sync::{Arc, Mutex, RwLock},
};

use juiz_sdk::anyhow;
use juiz_sdk::identifier::ConnectionIdentifier;

use crate::brokers::crud::localize_identifier::is_same_broker;
use crate::brokers::{create_broker_proxy_factory_impl, BrokerProxy, BrokerProxyFactory};
use crate::{core::CoreWorker, prelude::*};

use crate::brokers::{CRUDBrokerProxy, CRUDBrokerProxyAdapter};
use crate::telemetry::{self, BrokerMethod, BrokerRequest, BrokerSpan};
use reqwest::blocking::{RequestBuilder, Response};
use thiserror::Error;

#[derive(Error, Debug, PartialEq)]
pub(crate) enum HTTPBrokerError {
    #[error("HTTPStatusError (status_code={status_code:}), message_body={message}")]
    HTTPStatusError {
        status_code: reqwest::StatusCode,
        message: String,
    },
}

/// `host[:port]` を分ける。IPv6 は `[addr]:port` (または `[addr]`) と書く。ポートが無ければ 8080。
/// IPv6 の住所は `[...]` を付けたまま返す (URL にそのまま入れるため、issue #745)
fn name_to_host_and_port<'a>(name: &'a String) -> JuizResult<(&'a str, i64)> {
    let err = || {
        anyhow::Error::from(JuizError::BrokerNameCanNotResolveToURLError {
            given_name: name.clone(),
        })
    };
    let (host, port) = if name.starts_with('[') {
        let close = name.find(']').ok_or_else(err)?;
        let (host, rest) = name.split_at(close + 1);
        match rest {
            "" => (host, None),
            _ => (host, Some(rest.strip_prefix(':').ok_or_else(err)?)),
        }
    } else {
        let mut tokens = name.split(':');
        let host = tokens.next().ok_or_else(err)?;
        (host, tokens.next())
    };
    match port {
        None => Ok((host, 8080)),
        Some(p) => Ok((host, p.parse()?)),
    }
}

pub struct HTTPBrokerProxy {
    base_url: String,
    /// つなぎ先 (CLIENT span の server.address・server.port、docs/spec/telemetry.md §6.6)
    host: String,
    port: u16,
    /// 接続（keep-alive）を使い回すため、呼び出しごとに作らずこの 1 つを使う
    client: reqwest::blocking::Client,
}

impl HTTPBrokerProxy {
    pub fn new(manifest: &Value) -> JuizResult<HTTPBrokerProxy> {
        log::trace!("new({manifest:}) called");
        let name = obj_get_str(manifest, "name")?.to_string();
        let (addr, port) = name_to_host_and_port(&name)?;
        Ok(HTTPBrokerProxy {
            client: new_client(addr)?,
            host: addr.to_owned(),
            port: u16::try_from(port).unwrap_or_default(),
            base_url: "http://".to_string() + addr + ":" + i64::to_string(&port).as_str() + "/api",
        })
    }
}

/// HTTP クライアントを作る。
///
/// 宛先が `localhost` のときは、名前解決の結果を 127.0.0.1 → ::1 の順に固定する (issue #407)。
/// HTTP ブローカーは既定で 0.0.0.0 (IPv4 だけ) で待つが、Windows では `localhost` が ::1 を先に返し、
/// しかも ::1 への接続は拒否されてもすぐに失敗にならない (SYN を再送する)。reqwest (hyper-util) は
/// Happy Eyeballs で 300ms 待ってから IPv4 を試すので、新しい接続のたびに 300ms 余分にかかっていた。
/// IPv4 を先にすれば、IPv6 だけで待つサーバー (`host: "::"`) にも 300ms 後に ::1 でつながる。
/// URL の名前は `localhost` のままなので、Host ヘッダ (自分宛の判定、issue #361) は変わらない。
fn new_client(host: &str) -> JuizResult<reqwest::blocking::Client> {
    let mut builder = reqwest::blocking::Client::builder();
    if host.eq_ignore_ascii_case("localhost") {
        // ポート 0 は「URL のポートを使う」の意味
        builder = builder.resolve_to_addrs(
            host,
            &[
                std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0)),
            ],
        );
    }
    Ok(builder.build()?)
}

/// コネクションの識別子の、送り先の System を指す端を core にする (issue #19)。
///
/// 系をまたぐ接続では片端が別の System の Process なので、送り先を指さない端は残す (issue #775)。
/// 両端が同じブローカーを指すときは、住所の書き方 (ホスト名と IP など) が違っても送り先のものとみなす
fn localize_connection_identifier(value: &str, server: &str) -> String {
    let Ok(mut id) = ConnectionIdentifier::try_from(value.to_owned()) else {
        return value.to_owned();
    };
    let same_broker = id.source_identifier.broker_type_name
        == id.destination_identifier.broker_type_name
        && id.source_identifier.broker_name == id.destination_identifier.broker_name;
    for end in [&mut id.source_identifier, &mut id.destination_identifier] {
        if same_broker
            || (end.broker_type_name == "http" && is_same_broker(&end.broker_name, server))
        {
            end.broker_type_name = "core".to_owned();
            end.broker_name = "core".to_owned();
        }
    }
    id.into()
}

fn construct_param(key: &String, value: &String) -> String {
    if key == "identifier"
        && (value.starts_with("transform://") || value.starts_with("pose_listener://"))
    {
        // Transform・Pose 通知の ID は中に core の ID を持つので、そのまま送る (issue #370)
        key.clone() + "=" + value.as_str()
    } else if key == "identifier" && value.contains("://") {
        // 解析できない識別子はそのまま送り、サーバ側でエラーにする (issue #35)。
        // `://` を含まないもの (composite/* に渡す Composite の型名、issue #171) は識別子として解析しない
        match IdentifierStruct::try_from(value.clone()) {
            Ok(mut id_struct) => {
                id_struct.broker_type_name = "core".to_owned();
                id_struct.broker_name = "core".to_owned();
                let new_id: String = id_struct.into();
                key.clone() + "=" + new_id.as_str()
            }
            Err(_) => key.clone() + "=" + value.as_str(),
        }
    } else {
        (key).clone() + "=" + (value).as_str()
    }
}

fn construct_url(
    base_url: &String,
    class_name: &str,
    function_name: &str,
    param: &HashMap<String, String>,
) -> String {
    let url = base_url.clone() + "/" + class_name + "/" + function_name;
    if param.len() == 0 {
        return url;
    }
    // container/pose・set_pose の identifier は別 System の Container (ブローカー付きの ID) でもよいので書き換えない。
    // このサーバー自身を指す ID はサーバー側で core の ID に直す (localize_identifier、transformations.md §19.8)
    // container/model・model_info も同じ (別 System の Container を中継する、container-model.md §6.1)
    let keep_identifier = class_name == "container"
        && matches!(function_name, "pose" | "set_pose" | "model" | "model_info" | "set_model");
    let m = param.iter().map(|(k, v)| {
        if keep_identifier && k == "identifier" {
            k.clone() + "=" + v.as_str()
        } else if k == "identifier" && v.starts_with("connection://") {
            // 別の System から回す ID は、回す側の System での ID のまま送る (issue #775)
            if param.contains_key("requester_system") {
                k.clone() + "=" + v.as_str()
            } else {
                let server = base_url
                    .trim_start_matches("http://")
                    .trim_end_matches("/api");
                k.clone() + "=" + localize_connection_identifier(v, server).as_str()
            }
        } else {
            construct_param(k, v)
        }
    });
    return url + "?" + m.collect::<Vec<String>>().join("&").as_str();
}

/// 要求のヘッダに `traceparent`・`tracestate` を書く (docs/spec/telemetry.md §7.2)
fn traced(request: RequestBuilder, span: &BrokerSpan) -> RequestBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    span.inject(|k, v| {
        if let (Ok(k), Ok(v)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(&v),
        ) {
            headers.insert(k, v);
        }
    });
    if headers.is_empty() {
        request
    } else {
        request.headers(headers)
    }
}

impl HTTPBrokerProxy {
    /// 要求の CLIENT span を始める (docs/spec/telemetry.md §6.6)
    fn span(
        &self,
        method: BrokerMethod,
        class_name: &str,
        function_name: &str,
        param: &HashMap<String, String>,
    ) -> BrokerSpan {
        telemetry::broker_client_span(
            &BrokerRequest {
                broker_type: "http",
                method,
                class_name,
                function_name,
                identifier: param.get("identifier").map(String::as_str),
            },
            Some((&self.host, self.port)),
        )
    }

    fn status_error(response: Response) -> anyhow::Error {
        anyhow::Error::from(HTTPBrokerError::HTTPStatusError {
            status_code: response.status(),
            message: response.text().unwrap_or_default(),
        })
    }

    /// `container/model` (docs/spec/container-model.md §6.2・§6.3)。HTTP では中身が生のバイト列で届くので、
    /// `container/model_info` と合わせて JSON の経路の形 `{info, data: <base64>}` にする。
    /// 2 つの間にファイルが書き換わった (ETag と info.sha256 が違う) ら、一度だけやり直す
    fn read_container_model(
        &self,
        param: &HashMap<String, String>,
        span: &BrokerSpan,
    ) -> JuizResult<CapsulePtr> {
        let url = construct_url(&self.base_url, "container", "model", param);
        let info_url = construct_url(&self.base_url, "container", "model_info", param);
        for _ in 0..2 {
            let response = traced(self.client.get(url.clone()), span).send()?;
            if response.status() != 200 {
                return Err(Self::status_error(response));
            }
            let etag = response
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.trim_matches('"').to_owned())
                .unwrap_or_default();
            let data = response.bytes()?.to_vec();
            let response = traced(self.client.get(info_url.clone()), span).send()?;
            if response.status() != 200 {
                return Err(Self::status_error(response));
            }
            let info = response.json::<Value>()?;
            let d = crate::models::ContainerModelData { info, data };
            if d.sha256() == etag {
                return Ok(d.to_value().into());
            }
            log::debug!("container/model: the model file changed between model and model_info. Retrying");
        }
        Err(anyhow::anyhow!(JuizError::ContainerModelInvalidError {
            message: "model file keeps changing while being read".to_owned()
        }))
    }
}

impl HTTPBrokerProxy {
    fn read_value(
        &self,
        class_name: &str,
        function_name: &str,
        param: &HashMap<String, String>,
        span: &BrokerSpan,
    ) -> JuizResult<CapsulePtr> {
        let url = construct_url(&self.base_url, class_name, function_name, param);
        log::trace!("【read】(url={url:})に対してリクエストをします。");
        let response = traced(self.client.get(url.clone()), span).send()?;
        if response.status() != 200 {
            log::error!("HTTPBrokerProxy.read(url={url:})が失敗しました。Responseは{response:?}");
            // create などと同じく、サーバーのエラーメッセージ (本文) を載せる (issue #171)
            return Err(Self::status_error(response));
        }
        let value = response.json::<Value>()?;
        log::debug!("【read】Responseは{value:}");
        Ok(value.into())
    }
}

impl CRUDBrokerProxy for HTTPBrokerProxy {
    fn create(
        &self,
        class_name: &str,
        function_name: &str,
        payload: Value,
        param: std::collections::HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】HTTPBrokerProxy({}).create({class_name:}, {function_name}, {payload}, {param:?})", self.base_url);
        let span = self.span(BrokerMethod::Create, class_name, function_name, &param);
        let request = self
            .client
            .post(construct_url(
                &self.base_url,
                class_name,
                function_name,
                &param,
            ))
            .json(&payload);
        let result = match traced(request, &span).send() {
            Err(e) => Err(anyhow::Error::from(e)),
            Ok(response) => {
                let status_code = response.status();
                if status_code != 200 {
                    log::error!("HTTPBrokerProxy.create() failed. Response is {response:?}");
                    Err(anyhow::Error::from(HTTPBrokerError::HTTPStatusError {
                        status_code,
                        message: response.text().unwrap_or_default(),
                    }))
                } else {
                    response
                        .json::<Value>()
                        .map(CapsulePtr::from)
                        .map_err(anyhow::Error::from)
                }
            }
        };
        span.record(&result);
        result
    }

    fn delete(
        &self,
        class_name: &str,
        function_name: &str,
        param: std::collections::HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        log::trace!(
            "【呼出】HTTPBrokerProxy({}).delete({class_name:}, {function_name}, {param:?})",
            self.base_url
        );
        let span = self.span(BrokerMethod::Delete, class_name, function_name, &param);
        let request = self.client.delete(construct_url(
            &self.base_url,
            class_name,
            function_name,
            &param,
        ));
        let result = match traced(request, &span).send() {
            Err(e) => Err(anyhow::Error::from(e)),
            Ok(response) => {
                let status_code = response.status();
                if status_code != 200 {
                    log::error!("HTTPBrokerProxy.delete() failed. Response is {response:?}");
                    Err(anyhow::Error::from(HTTPBrokerError::HTTPStatusError {
                        status_code,
                        message: response.text().unwrap_or_default(),
                    }))
                } else {
                    response
                        .json::<Value>()
                        .map(CapsulePtr::from)
                        .map_err(anyhow::Error::from)
                }
            }
        };
        span.record(&result);
        result
    }

    fn read(
        &self,
        class_name: &str,
        function_name: &str,
        param: std::collections::HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        log::trace!(
            "【呼出】HTTPBrokerProxy({}).read({class_name:}, {function_name}, {param:?})",
            self.base_url
        );

        let span = self.span(BrokerMethod::Read, class_name, function_name, &param);
        let result = if class_name == "container" && function_name == "model" {
            self.read_container_model(&param, &span)
        } else {
            self.read_value(class_name, function_name, &param, &span)
        };
        span.record(&result);
        result
    }

    fn update(
        &self,
        class_name: &str,
        function_name: &str,
        payload: CapsuleMap,
        param: std::collections::HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】HTTPBrokerProxy({}).update({class_name:}, {function_name}, {payload}, {param:?})", self.base_url);
        let span = self.span(BrokerMethod::Update, class_name, function_name, &param);
        let result = self.update_impl(class_name, function_name, payload, &param, &span);
        span.record(&result);
        result
    }
}

impl HTTPBrokerProxy {
    fn update_impl(
        &self,
        class_name: &str,
        function_name: &str,
        payload: CapsuleMap,
        param: &HashMap<String, String>,
        span: &BrokerSpan,
    ) -> JuizResult<CapsulePtr> {
        let url = construct_url(&self.base_url, class_name, function_name, param);
        // 画像の引数があれば、サーバーが受け付ける multipart (画像は image/png) の PUT で送る (issue #233)
        let request = if payload.is_all_value()? {
            let v = Value::try_from(payload)?;
            self.client.patch(url).json(&v)
        } else {
            let boundary = format!("juiz-{}", uuid::Uuid::new_v4().simple());
            let body = capsule_map_to_multipart(&payload, &boundary)?;
            self.client
                .put(url)
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body)
        };
        match traced(request, span).send() {
            Err(e) => {
                // 呼び出し元がエラーを受け取って扱うので、ここでは debug に留める (issue #301)
                log::debug!("HttpBrokerProxy::update() failed. Error is {:?}", e);
                Err(anyhow::Error::from(e))
            }
            Ok(response) => {
                let status_code = response.status();
                if status_code != 200 {
                    log::error!("HTTPBrokerProxy.update() failed. Response is {response:?}");
                    return Err(anyhow::Error::from(HTTPBrokerError::HTTPStatusError {
                        status_code,
                        message: response.text().unwrap_or_default(),
                    }));
                }
                let is_png = response
                    .headers()
                    .get("content-type")
                    .is_some_and(|v| v == "image/png");
                if is_png {
                    image_png_response_to_capsule_ptr(response)
                } else {
                    match response.json::<Value>() {
                        Err(e) => Err(anyhow::Error::from(e)),
                        Ok(v) => Ok(v.into()),
                    }
                }
            }
        }
    }
}

/// CapsuleMap の値を multipart/form-data の本文にする。画像は PNG (image/png)、それ以外は JSON (application/json)。
/// サーバー側の読み方は http_router の read_multipart / multipart_parts_to_capsule_map
fn capsule_map_to_multipart(payload: &CapsuleMap, boundary: &str) -> JuizResult<Vec<u8>> {
    let mut body = Vec::new();
    for (name, capsule) in payload.iter() {
        let (content_type, data) = if capsule.is_image()? {
            let mut png = std::io::Cursor::new(Vec::new());
            capsule
                .lock_as_image(|img| img.write_to(&mut png, juiz_sdk::image::ImageFormat::Png))??;
            ("image/png", png.into_inner())
        } else {
            let v = capsule.lock_as_value(|v| serde_json::to_vec(v))??;
            ("application/json", v)
        };
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\nContent-Type: {content_type}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok(body)
}

fn image_png_response_to_capsule_ptr(mut response: Response) -> JuizResult<CapsulePtr> {
    let mut buf: Vec<u8> = Vec::new();
    let _result = response.read_to_end(&mut buf)?;
    let image = juiz_sdk::image::load_from_memory(buf.as_ref())?;
    Ok(image.into())
}

fn create_broker_proxy_function(
    _core_broker: &CoreWorker,
    manifest: Value,
) -> JuizResult<Arc<RwLock<dyn BrokerProxy>>> {
    let name = obj_get_str(&manifest, "name")?;
    Ok(CRUDBrokerProxyAdapter::new(
        "HTTPBrokerProxy",
        "http",
        name,
        Box::new(HTTPBrokerProxy::new(&manifest)?),
    )?)
}

pub fn http_broker_proxy_factory() -> JuizResult<Arc<Mutex<dyn BrokerProxyFactory>>> {
    let manifest = jvalue!({
        "type_name": "http"
    });
    create_broker_proxy_factory_impl(manifest, create_broker_proxy_function)
}

#[cfg(test)]
mod name_tests {
    use super::name_to_host_and_port;

    #[test]
    fn splits_host_and_port() {
        assert_eq!(name_to_host_and_port(&"localhost:8000".to_owned()).unwrap(), ("localhost", 8000));
        assert_eq!(name_to_host_and_port(&"localhost".to_owned()).unwrap(), ("localhost", 8080));
        assert_eq!(name_to_host_and_port(&"[::1]:8000".to_owned()).unwrap(), ("[::1]", 8000));
        assert_eq!(name_to_host_and_port(&"[fe80::1]".to_owned()).unwrap(), ("[fe80::1]", 8080));
        assert!(name_to_host_and_port(&"[::1".to_owned()).is_err());
        assert!(name_to_host_and_port(&"[::1]8000".to_owned()).is_err());
        assert!(name_to_host_and_port(&"localhost:x".to_owned()).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::localize_connection_identifier;

    #[test]
    fn connection_identifier_keeps_end_of_other_system() {
        let localize = |id: &str| localize_connection_identifier(id, "127.0.0.1:8000");
        // 送り先を指す端だけを core にする
        assert_eq!(
            localize("connection://http://localhost:8000/process/a::t|x|http://localhost:8001/process/b::t"),
            "connection://core://core/process/a::t|x|http://localhost:8001/process/b::t"
        );
        assert_eq!(
            localize("connection://http://localhost:8001/process/b::t|x|core://core/process/a::t"),
            "connection://http://localhost:8001/process/b::t|x|core://core/process/a::t"
        );
        // 両端が同じブローカーなら、住所の書き方が違っても送り先のもの
        assert_eq!(
            localize("connection://http://robot:8000/process/a::t|x|http://robot:8000/process/b::t"),
            "connection://core://core/process/a::t|x|core://core/process/b::t"
        );
        // 解析できないものはそのまま送り、サーバー側でエラーにする
        assert_eq!(localize("connection://broken"), "connection://broken");
    }
}
