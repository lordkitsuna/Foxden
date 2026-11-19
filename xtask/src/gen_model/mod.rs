//! `gen-model`: generate wire types for `jf-model` from the OpenAPI spec.
//!
//! `cargo xtask gen-model` writes the generated files;
//! `cargo xtask gen-model --check` regenerates in memory and exits 1 if any
//! file on disk differs (no writes).

mod enums;
mod graph;
mod naming;
mod objects;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The OpenAPI spec (relative to the workspace root).
const SPEC: &str = "spec/jellyfin-openapi-10.11.11.json";
/// Directory the generated files are written to.
const GENERATED_DIR: &str = "crates/jf-model/src/generated";

/// Format generated code with rustfmt, so the files on disk, `--check` and
/// `cargo fmt --check` all agree.
fn rustfmt(code: &str) -> Result<String> {
    let mut child = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running rustfmt")?;
    child
        .stdin
        .take()
        .context("rustfmt stdin")?
        .write_all(code.as_bytes())
        .context("writing to rustfmt")?;
    let output = child.wait_with_output().context("waiting for rustfmt")?;
    if !output.status.success() {
        bail!(
            "rustfmt failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8(output.stdout).context("rustfmt output is not UTF-8")
}

/// Load the spec and produce all generated files as (relative path, content).
fn files(spec: &Value) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    files.insert("enums.rs".to_owned(), rustfmt(&enums::render(spec)?)?);
    let objects = objects::render(spec)?;
    println!(
        "gen-model: {} object structs; oneOf placeholders: {}; boxed fields: {}",
        objects.structs,
        objects.placeholders.join(", "),
        objects.boxed.join(", ")
    );
    files.insert("objects.rs".to_owned(), rustfmt(&objects.text)?);
    Ok(files)
}

/// Generate (writing files) or check (comparing in memory, no writes).
pub fn run(check: bool) -> Result<i32> {
    let text = fs::read_to_string(SPEC).with_context(|| format!("reading {SPEC}"))?;
    let spec: Value = text
        .parse()
        .with_context(|| format!("parsing {SPEC} as JSON"))?;
    let files = files(&spec)?;
    if check {
        let mut stale = Vec::new();
        for (rel, expected) in &files {
            let path = PathBuf::from(GENERATED_DIR).join(rel);
            let on_disk = fs::read_to_string(&path).unwrap_or_default();
            if on_disk != *expected {
                stale.push(path);
            }
        }
        if stale.is_empty() {
            return Ok(0);
        }
        eprintln!("generated files are stale, run `cargo xtask gen-model`:");
        for path in &stale {
            eprintln!("  {}", path.display());
        }
        return Ok(1);
    }
    for (rel, content) in &files {
        let path = PathBuf::from(GENERATED_DIR).join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        fs::write(&path, content).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(0)
}
