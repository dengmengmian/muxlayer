//! Errors surfaced by the network center. Every error carries a stable code
//! plus a human readable message; credential material never appears in error
//! text.

use meshvia_types::MeshError;
use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

pub type NetworkResult<T> = Result<T, NetworkError>;

impl NetworkError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(
        code: impl Into<String>,
        message: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            detail: Some(detail.into()),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("network_invalid_configuration", message)
    }
}

impl fmt::Display for NetworkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            Some(detail) if !detail.is_empty() => write!(f, "{}: {}", self.message, detail),
            _ => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for NetworkError {}

impl From<MeshError> for NetworkError {
    fn from(error: MeshError) -> Self {
        let code = format!("{:?}", error.code)
            .chars()
            .enumerate()
            .map(|(index, character)| {
                if index > 0 && character.is_uppercase() {
                    format!("_{}", character.to_ascii_lowercase())
                } else {
                    character.to_ascii_lowercase().to_string()
                }
            })
            .collect::<String>();
        let message = error
            .context
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("{:?}", error.code));
        Self {
            code,
            message,
            detail: None,
        }
    }
}

impl From<std::io::Error> for NetworkError {
    fn from(error: std::io::Error) -> Self {
        Self::with_detail("network_io_error", "本地文件操作失败", error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_types::ErrorCode;

    #[test]
    fn mesh_error_converts_to_snake_case_code() {
        let error = MeshError::with_context(ErrorCode::InvalidConfiguration, "bad config");
        let mapped = NetworkError::from(error);
        assert_eq!(mapped.code, "invalid_configuration");
        assert_eq!(mapped.message, "bad config");
    }
}
