use juiz_sdk::serde;
use serde::Deserialize;
use utoipa::OpenApi;

use utoipa::ToSchema;

use crate::prelude::*;

#[allow(dead_code)]
#[derive(Deserialize, ToSchema)]
pub struct IdentifierManifest {
    // Identifier
    identifier: String,
}

#[allow(dead_code)]
#[derive(Deserialize, ToSchema)]
pub struct CreateConnectionRequest {
    source: IdentifierManifest,
    destination: IdentifierManifest,
    arg_name: String,
}

/// `connection/create` の本体の型 (表から作った定義に足す、issue #747)
#[derive(OpenApi)]
#[openapi(components(schemas(CreateConnectionRequest, IdentifierManifest)))]
pub struct ApiDoc;

/// 表から作った `connection/create` の本体に [`CreateConnectionRequest`] を参照させる
pub fn add_connection_schemas(api: &mut Value) {
    if api
        .pointer("/components/schemas/CreateConnectionRequest")
        .is_none()
    {
        return;
    }
    if let Some(c) = api
        .pointer_mut("/paths/~1api~1connection~1create/post/requestBody/content/application~1json")
    {
        c["schema"] = jvalue!({ "$ref": "#/components/schemas/CreateConnectionRequest" });
    }
}
