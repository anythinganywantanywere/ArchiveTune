//! `.arch` package reading + verification — the installer side of
//! `MODULES.md` (§Package and install). A package is a ZIP holding
//! `manifest.json` + `provider.js` (+ optional `icon.png`).
//!
//! The JavaScript itself is NOT executed here: running a module needs
//! `rquickjs`, which is not in the local registry cache (same blocker as
//! M1). What is verified: manifest contract, script checksum, icon
//! checksum + PNG magic.

use atune_core::zip::ZipArchive;
use atune_core::{AtuneError, Result};

use crate::manifest::{sha256_hex, ModuleManifest, MODULE_ENTRY, MODULE_ICON};

const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

pub struct VerifiedPackage {
    pub manifest: ModuleManifest,
    pub script: Vec<u8>,
    pub icon: Option<Vec<u8>>,
}

/// Read a `.arch` package (ZIP bytes) and verify it.
///
/// # Errors
/// Returns `AtuneError::Parse` for a malformed archive/manifest and
/// `AtuneError::InvalidArgument` for contract or checksum violations.
pub fn read_package(bytes: &[u8]) -> Result<VerifiedPackage> {
    let archive = ZipArchive::open(bytes)?;
    let manifest_bytes = archive.read("manifest.json")?;
    let manifest_text = String::from_utf8(manifest_bytes).map_err(|e| AtuneError::Parse {
        context: "module-manifest",
        message: e.to_string(),
    })?;
    let manifest = ModuleManifest::parse(&manifest_text)?;
    let script = archive.read(MODULE_ENTRY)?;
    manifest.verify_script(&script)?;
    let icon = match &manifest.module.icon {
        Some(_) => {
            let png = archive.read(MODULE_ICON)?;
            if !png.starts_with(&PNG_MAGIC) {
                return Err(AtuneError::InvalidArgument(
                    "icon.png is not a PNG".to_string(),
                ));
            }
            if let Some(expected) = &manifest.icon_sha256 {
                if sha256_hex(&png) != *expected {
                    return Err(AtuneError::InvalidArgument(
                        "icon.png sha256 mismatch".to_string(),
                    ));
                }
            }
            Some(png)
        }
        None => None,
    };
    Ok(VerifiedPackage {
        manifest,
        script,
        icon,
    })
}
