//! Error type shared by all atune crates. `thiserror` in libraries,
//! `anyhow` only in bin/tools (AGENT.md §2).
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AtuneError {
    #[error("not implemented yet: {0}")]
    NotImplemented(&'static str),
    #[error("network error: {0}")]
    Network(String),
    #[error("parse error in {context}: {message}")]
    Parse {
        context: &'static str,
        message: String,
    },
    #[error("database error: {0}")]
    Database(String),
    #[error("module error [{failure}]: {message}")]
    Module {
        failure: &'static str,
        message: String,
    },
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("timeout after {0:?}")]
    Timeout(std::time::Duration),
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, AtuneError>;
