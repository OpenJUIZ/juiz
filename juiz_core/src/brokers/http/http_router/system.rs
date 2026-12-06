//! `/api/system/openapi.json` (古い口、any.rs から)
use axum::Json;

use crate::prelude::*;

pub fn system_openapi_handler() -> Json<juiz_sdk::serde_json::Value> {
    Json(jvalue!({
        "openapi": "3.0.1",
        "info": {
            "title": "system openapi",
            "license": "MIT",
            "version": "0.0.1",
        },
        "servers": [
            {
                "url": "http://localhost:8000",
                "description": "localhost"
            }
        ],
        "paths": {
            "/system/list" : {
                "get": {
                    "responses": {
                        "200": {
                            "description": "",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "$ref" : "#/components/schemas/Recipe"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        },
        "components" : {
            "schemas": {
                "Recipe": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "integer",
                            "format": "int64"
                        }
                    }
                }
            }
        }
    }))
}
