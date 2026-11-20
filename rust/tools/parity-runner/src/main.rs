//! Parity runner (AGENT.md §6): run the Kotlin and Rust parsers on the
//! same recorded fixture and diff the JSON output. Fixtures must have
//! cookies/tokens/PII stripped before commit. M2 fills in the Innertube
//! comparison; this binary is the harness skeleton.
use anyhow::{Context, Result};
use std::path::PathBuf;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let fixture = args.get(1).map(PathBuf::from).context(
        "usage: parity-runner <fixture-dir>  (fixture dir holds recorded responses, PII stripped)",
    )?;
    if !fixture.is_dir() {
        anyhow::bail!("fixture dir not found: {}", fixture.display());
    }
    println!(
        "parity-runner: fixture dir {} — no comparators wired yet (M2)",
        fixture.display()
    );
    Ok(())
}
