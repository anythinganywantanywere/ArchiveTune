//! Module error taxonomy — port of `ModuleFailure`, `ModuleLoadStage` and
//! `ModuleException` in `modules/ModuleModels.kt`.
//!
//! Every failure the Kotlin runtime can raise carries a `ModuleFailure`, an
//! optional load stage and an optional diagnostic code (e.g.
//! `EXT_NETWORK_PERMISSION`, `ARCH_CHECKSUM`). The diagnostic code is part
//! of the contract (`MODULES.md` § Failures and diagnostics) and is kept
//! verbatim so shell-side diagnostics match Kotlin's.

use atune_core::AtuneError;
use std::fmt::{Display, Formatter};

/// Port of `ModuleFailure` (`ModuleModels.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleFailure {
    InvalidDocument,
    Unsupported,
    InvalidConfiguration,
    Network,
    Timeout,
    Execution,
    Integrity,
}

impl ModuleFailure {
    /// Uppercase name, as in Kotlin (`failure.name`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidDocument => "INVALID_DOCUMENT",
            Self::Unsupported => "UNSUPPORTED",
            Self::InvalidConfiguration => "INVALID_CONFIGURATION",
            Self::Network => "NETWORK",
            Self::Timeout => "TIMEOUT",
            Self::Execution => "EXECUTION",
            Self::Integrity => "INTEGRITY",
        }
    }
}

impl Display for ModuleFailure {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Port of `ModuleLoadStage` (`ModuleModels.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleLoadStage {
    Download,
    Decode,
    Engine,
    Host,
    Provider,
    Manifest,
    Storage,
}

impl ModuleLoadStage {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Download => "DOWNLOAD",
            Self::Decode => "DECODE",
            Self::Engine => "ENGINE",
            Self::Host => "HOST",
            Self::Provider => "PROVIDER",
            Self::Manifest => "MANIFEST",
            Self::Storage => "STORAGE",
        }
    }
}

impl Display for ModuleLoadStage {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Port of `ModuleException` (`ModuleModels.kt`).
#[derive(Debug)]
pub struct ModuleError {
    pub failure: ModuleFailure,
    pub stage: Option<ModuleLoadStage>,
    pub diagnostic: Option<String>,
}

impl ModuleError {
    #[must_use]
    pub fn new(failure: ModuleFailure) -> Self {
        Self {
            failure,
            stage: None,
            diagnostic: None,
        }
    }

    #[must_use]
    pub fn with_stage(failure: ModuleFailure, stage: ModuleLoadStage) -> Self {
        Self {
            failure,
            stage: Some(stage),
            diagnostic: None,
        }
    }

    #[must_use]
    pub fn with_diagnostic(failure: ModuleFailure, diagnostic: &str) -> Self {
        Self {
            failure,
            stage: None,
            diagnostic: Some(diagnostic.to_string()),
        }
    }

    #[must_use]
    pub fn full(failure: ModuleFailure, stage: ModuleLoadStage, diagnostic: &str) -> Self {
        Self {
            failure,
            stage: Some(stage),
            diagnostic: Some(diagnostic.to_string()),
        }
    }
}

impl Display for ModuleError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "module {}", self.failure)?;
        if let Some(stage) = self.stage {
            write!(f, " [{stage}]")?;
        }
        if let Some(diagnostic) = &self.diagnostic {
            write!(f, " ({diagnostic})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ModuleError {}

impl From<ModuleError> for AtuneError {
    fn from(error: ModuleError) -> Self {
        AtuneError::Module {
            failure: error.failure.as_str(),
            message: error.to_string(),
        }
    }
}

/// Module-local result type; converts to `atune_core::Result` at the
/// crate's public boundary via `From<ModuleError> for AtuneError`.
pub type ModuleResult<T> = Result<T, ModuleError>;
