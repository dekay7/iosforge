//! Error types for iosforge.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ForgeError {
    #[error("{message}")]
    Operational { message: String, exit_code: i32 },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl ForgeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self::Operational {
            message: message.into(),
            exit_code: 1,
        }
    }

    pub fn with_code(message: impl Into<String>, exit_code: i32) -> Self {
        Self::Operational {
            message: message.into(),
            exit_code,
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Operational { exit_code, .. } => *exit_code,
            Self::Io(_) => 1,
        }
    }
}

pub type Result<T> = std::result::Result<T, ForgeError>;
