//! Errors as clients see them: section 6 of the common interface.

use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// Of HTTP.
    pub status: u16,
    pub code: &'static str,
    /// For the model. It says what to do, and repeats nothing that a program
    /// wrote.
    pub message: String,
    /// For the user alone, by the same rule.
    pub detail: Option<String>,
}

impl Error {
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Error {
        Error {
            status,
            code,
            message: message.into(),
            detail: None,
        }
    }

    pub fn invalid(message: impl Into<String>) -> Error {
        Error::new(400, "invalid_request", message)
    }

    pub fn to_json(&self) -> Value {
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(detail) = &self.detail {
            error["detail"] = detail.as_str().into();
        }
        json!({ "error": error })
    }
}
