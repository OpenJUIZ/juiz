//! Transformations の API の OpenAPI 定義の値の型 (issue #370、仕様 docs/spec/transformations.md §13.1)
//!
//! 処理は any.rs の汎用ハンドラから crud_callback_container/transformations.rs に届く。
//! パス・パラメータは API の対応表から作り (openapi.rs、issue #747)、
//! 値の型 (`juiz_std.geometry` の Pose・PoseStamped・Transform) は [`add_transformations_schemas`] が
//! `components.schemas` への参照として足す。
use crate::prelude::*;

const POSE_STAMPED: &str = "juiz_std.geometry.PoseStamped";
const POSE: &str = "juiz_std.geometry.Pose";
const TRANSFORM: &str = "juiz_std.geometry.Transform";
const VECTOR3: &str = "juiz_std.geometry.Vector3";
const QUATERNION: &str = "juiz_std.geometry.Quaternion";

fn schema_ref(name: &str) -> Value {
    jvalue!({ "$ref": format!("#/components/schemas/{name}") })
}

fn set(api: &mut Value, pointer: &str, schema: Value) {
    if let Some(v) = api.pointer_mut(pointer) {
        *v = jvalue!({ "application/json": { "schema": schema } });
    }
}

fn set_response(api: &mut Value, path: &str, method: &str, schema: Value) {
    let pointer = format!("/paths/{}/{method}/responses/200", path.replace('/', "~1"));
    if let Some(r) = api.pointer_mut(&pointer) {
        r["content"] = jvalue!({ "application/json": { "schema": schema } });
    }
}

/// OpenAPI 定義の Transformations の API に、値の型 (`components.schemas` の `juiz_std.geometry` の型) を書き足す。
/// `components.schemas` に型が無ければ何もしない
pub fn add_transformations_schemas(api: &mut Value) {
    if api
        .pointer(&format!("/components/schemas/{POSE_STAMPED}"))
        .is_none()
    {
        return;
    }
    set_response(api, "/api/container/pose", "get", schema_ref(POSE_STAMPED));
    set_response(
        api,
        "/api/container/set_pose",
        "patch",
        schema_ref(POSE_STAMPED),
    );
    set(
        api,
        "/paths/~1api~1container~1set_pose/patch/requestBody/content",
        jvalue!({
            "type": "object",
            "required": ["reference", "pose"],
            "properties": {
                "reference": {"type": "string", "description": "基準 Container の ID か名前"},
                "pose": schema_ref(POSE),
            }
        }),
    );
    let transform_profile = jvalue!({
        "type": "object",
        "properties": {
            "identifier": {"type": "string"},
            "source": {"type": "string"},
            "destination": {"type": "string"},
            "transform": schema_ref(TRANSFORM),
            "stamp": schema_ref("juiz_std.common.Time"),
            "remote": {
                "type": "object",
                "description": "System をまたぐ Transform の取り込みの様子 (§19.10)",
                "properties": {
                    "system": {"type": "string", "nullable": true},
                    "rate": {"type": "number"},
                    "timeout": {"type": "number"},
                    "state": {"type": "string", "enum": ["ok", "stale", "lost"]},
                    "last_success": schema_ref("juiz_std.common.Time"),
                }
            },
        }
    });
    for (path, method) in [
        ("/api/transform/profile", "get"),
        ("/api/transform/create", "post"),
        ("/api/transform/update", "patch"),
        ("/api/transform/destroy", "delete"),
    ] {
        set_response(api, path, method, transform_profile.clone());
    }
    set(
        api,
        "/paths/~1api~1transform~1create/post/requestBody/content",
        jvalue!({
            "type": "object",
            "required": ["source", "destination"],
            "properties": {
                "source": {"type": "string", "description": "始点 (親) の Container の ID か名前"},
                "destination": {"type": "string", "description": "終点 (子) の Container の ID か名前"},
                "translation": schema_ref(VECTOR3),
                "rotation": schema_ref(QUATERNION),
                "rate": {"type": "number", "description": "System をまたぐ Transform の取り込みの周期 [Hz] (既定 10.0)"},
                "timeout": {"type": "number", "description": "取り込めないとき写しを消すまでの時間 [秒] (既定 3.0)"},
                "source_system": {"type": "string", "description": "別 System から回されたとき、始点の System の UUID"},
            }
        }),
    );
    set(
        api,
        "/paths/~1api~1transform~1update/patch/requestBody/content",
        jvalue!({
            "type": "object",
            "properties": {
                "translation": schema_ref(VECTOR3),
                "rotation": schema_ref(QUATERNION),
            }
        }),
    );
}
