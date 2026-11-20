//! atune-modules — sandboxed `.arch` module runtime (M6).
//! Kotlin: `modules/` (11 files, 2.052 lines: `ModuleRuntime.kt`,
//! `ModuleExtensionHost.kt`, `ModuleCatalogReader.kt`,
//! `ModulePackageReader.kt`, `ModuleHttpClient.kt`, `ModuleModels.kt`,
//! ...). Spec: `MODULES.md` (806 lines).
//! Sandbox rule: capability whitelist; no direct FS/network access
//! outside the host API (AGENT.md §8).
//!
//! Ported: manifest contract + package verification (checksum, icon),
//! source decoder (`8SM1.` envelope + template unwrap), JSON helpers,
//! module error taxonomy, HTTP client, storage, signed session,
//! extension host, package reader (`.arch` → source), extension
//! reader, catalog reader, and the QuickJS runtime (`ModuleRuntime`).
#![forbid(unsafe_code)]
pub mod catalog;
pub mod decoder;
pub mod error;
pub mod extension;
pub mod host;
pub mod http;
pub mod json;
pub mod manifest;
pub mod models;
pub mod package;
pub mod reader;
pub mod runtime;
pub mod session;
pub mod storage;
pub use catalog::{ModuleCatalogDocument, ModuleCatalogEntry, ModuleCatalogReader};
pub use manifest::ModuleManifest;
pub use models::{ModuleStream, ModuleTrack};
pub use package::{read_package, VerifiedPackage};
pub use runtime::{InspectedManifest, ModuleRuntime};
