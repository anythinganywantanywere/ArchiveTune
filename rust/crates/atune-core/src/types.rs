//! Minimal domain newtypes. Full entity mapping lives in atune-store (M3),
//! ported from Room entities in `app/.../db/entities/` (21 files carry
//! `@Entity`; schemas v1-33, 27 JSON files in `app/schemas/`).
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SongId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VideoId(pub String);

impl SongId {
    /// # Errors
    /// Returns `AtuneError::InvalidArgument` when `id` is empty.
    pub fn new(id: impl Into<String>) -> Result<Self, crate::AtuneError> {
        let id = id.into();
        if id.is_empty() {
            return Err(crate::AtuneError::InvalidArgument("empty song id".into()));
        }
        Ok(Self(id))
    }
}
