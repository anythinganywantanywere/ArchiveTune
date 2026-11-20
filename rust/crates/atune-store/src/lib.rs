//! atune-store — SQLite persistence, Room-compatible migrations (M3).
//! Kotlin: `app/.../db/` (40 files, 4.864 lines: entities, DAOs,
//! `InternalDatabase`). Acceptance: open a legacy DB without data loss;
//! migration test from EVERY schema version in `schema::SCHEMA_VERSIONS`.
//!
//! M3 status: `store::Store::open` implements `open()` + the
//! `UniversalMigration` reconcile + `MIGRATION_1_2` + the
//! `DatabaseCallback.onOpen` maintenance, verified against the exported
//! schema JSONs (`fixtures/room/*.json`). See `store.rs` for the known
//! limits (notably: `room_master_table` is never written).
#![forbid(unsafe_code)]
pub mod entities;
pub mod schema;
pub mod schema_sql;
pub mod store;
pub use schema::{
    CURRENT_VERSION, EVOLUTION, EXPORTED_SCHEMA_VERSIONS, LATEST_EXPORTED_VERSION,
    LATEST_SCHEMA_VERSION, SCHEMA_VERSIONS, TABLES, VIEWS,
};
pub use store::Store;
