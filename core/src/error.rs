//! Error type shared by the whole core. It is exported to Swift as a flat
//! `VelvetError` enum whose cases carry the rendered message.

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum VelvetError {
    #[error("network error: {0}")]
    Network(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("extension error: {0}")]
    Extension(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(String),
    /// Missing, rejected or expired credentials (tracking services).
    #[error("authorization error: {0}")]
    Auth(String),
    /// The operation is already running.
    #[error("busy: {0}")]
    Busy(String),
    /// Invalid, corrupt or unsupported backup.
    #[error("backup error: {0}")]
    Backup(String),
}

pub type Result<T, E = VelvetError> = std::result::Result<T, E>;

impl From<reqwest::Error> for VelvetError {
    fn from(e: reqwest::Error) -> Self {
        // `Display` of a reqwest error is only its outermost layer ("error sending request");
        // the useful part (DNS failure, refused, TLS alert, reset, ...) lives in the source chain.
        let e = e.without_url();
        let mut msg = e.to_string();
        let mut source = std::error::Error::source(&e);
        while let Some(cause) = source {
            let part = cause.to_string();
            if !msg.contains(&part) {
                msg.push_str(": ");
                msg.push_str(&part);
            }
            source = cause.source();
        }
        VelvetError::Network(msg)
    }
}
impl From<rusqlite::Error> for VelvetError {
    fn from(e: rusqlite::Error) -> Self {
        VelvetError::Database(e.to_string())
    }
}
impl From<std::io::Error> for VelvetError {
    fn from(e: std::io::Error) -> Self {
        VelvetError::Io(e.to_string())
    }
}
impl From<serde_json::Error> for VelvetError {
    fn from(e: serde_json::Error) -> Self {
        VelvetError::Parse(e.to_string())
    }
}
impl From<url::ParseError> for VelvetError {
    fn from(e: url::ParseError) -> Self {
        VelvetError::Parse(e.to_string())
    }
}
