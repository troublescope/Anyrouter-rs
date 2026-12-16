use crate::translate::Format;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
    pub fn body(&self, format: Format) -> Value {
        let kind = match self.status {
            401 => "authentication_error",
            403 => "permission_error",
            404 => "not_found_error",
            413 => "request_too_large",
            429 => "rate_limit_error",
            400 | 422 => "invalid_request_error",
            _ => "api_error",
        };
        if format == Format::Messages {
            json!({"type":"error", "error":{"type":kind,"message":self.message}})
        } else {
            json!({"error":{"type":kind,"message":self.message,"param":null,"code":self.status}})
        }
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

pub fn retryable(status: u16) -> bool {
    status == 429 || status >= 500
}

pub fn upstream_status(status: u16) -> u16 {
    match status {
        401 | 403 => 502,
        408 | 504 => 504,
        400..=599 => status,
        _ => 502,
    }
}
