//! WordPress REST error bodies: `{ "code", "message", "data": { "status" } }`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

/// One REST error and the HTTP status WordPress would send with it.
#[derive(Debug, Clone)]
pub struct RestError {
    code: String,
    message: String,
    status: StatusCode,
    data: Map<String, Value>,
}

/// One invalid query parameter inside `rest_invalid_param`.
pub struct ParamError {
    /// Key under `data.params` and `data.details`.
    pub name: String,
    pub code: &'static str,
    pub message: String,
    /// `data` of the inner error. JSON null when WordPress omits error data.
    pub data: Value,
}

impl RestError {
    pub fn new(code: impl Into<String>, message: impl Into<String>, status: StatusCode) -> Self {
        let mut data = Map::new();
        data.insert("status".to_string(), json!(status.as_u16()));
        Self {
            code: code.into(),
            message: message.into(),
            status,
            data,
        }
    }

    /// `WP_REST_Request` invalid-parameter envelope.
    pub fn invalid_params(errors: Vec<ParamError>) -> Self {
        let names = errors
            .iter()
            .map(|error| error.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let mut params = Map::new();
        let mut details = Map::new();
        for error in errors {
            params.insert(error.name.clone(), Value::String(error.message.clone()));
            details.insert(
                error.name,
                json!({
                    "code": error.code,
                    "message": error.message,
                    "data": error.data,
                }),
            );
        }
        let mut data = Map::new();
        data.insert("status".to_string(), json!(400));
        data.insert("params".to_string(), Value::Object(params));
        data.insert("details".to_string(), Value::Object(details));
        Self {
            code: "rest_invalid_param".to_string(),
            message: format!("Invalid parameter(s): {names}"),
            status: StatusCode::BAD_REQUEST,
            data,
        }
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Adds a field next to `data.status`. WordPress does this for extra error context.
    pub fn with_extra(mut self, key: impl Into<String>, value: Value) -> Self {
        self.data.insert(key.into(), value);
        self
    }

    pub fn body(&self) -> Value {
        json!({
            "code": self.code,
            "message": self.message,
            "data": self.data,
        })
    }
}

impl IntoResponse for RestError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}
