//! The `gen-model` command: render, format, then write or compare.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use serde_json::Value;

use crate::gen_model::enums;
use crate::gen_model::objects;

/// The OpenAPI spec (relative to the workspace root).
const SPEC: &str = "spec/jellyfin-openapi-10.11.11.json";
/// Directory the generated files are written to.
const GENERATED_DIR: &str = "crates/jf-model/src/generated";

/// What `run` does with the generated files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Write the files to disk.
    Write,
    /// Compare with the files on disk; write nothing.
    Check,
}

/// Format generated code with rustfmt, so the files on disk, `--check` and
/// `cargo fmt --check` all agree.
fn rustfmt(code: &str) -> Result<String> {
    use std::io::Write;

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

/// All generated files as (file name, content).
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
/// Returns the process exit code.
pub fn run(mode: Mode) -> Result<i32> {
    let text = fs::read_to_string(SPEC).with_context(|| format!("reading {SPEC}"))?;
    let spec: Value = serde_json::from_str(&text).with_context(|| format!("parsing {SPEC}"))?;
    let files = files(&spec)?;
    match mode {
        Mode::Check => Ok(check(&files)),
        Mode::Write => {
            write(&files)?;
            Ok(0)
        }
    }
}

/// Exit code 1 and a list of stale files if any differ from `files`.
fn check(files: &BTreeMap<String, String>) -> i32 {
    let mut stale = Vec::new();
    for (name, expected) in files {
        let path = PathBuf::from(GENERATED_DIR).join(name);
        let on_disk = fs::read_to_string(&path).unwrap_or_default();
        if on_disk != *expected {
            stale.push(path);
        }
    }
    if stale.is_empty() {
        return 0;
    }
    eprintln!("generated files are stale, run `cargo xtask gen-model`:");
    for path in &stale {
        eprintln!("  {}", path.display());
    }
    1
}

fn write(files: &BTreeMap<String, String>) -> Result<()> {
    fs::create_dir_all(GENERATED_DIR).with_context(|| format!("creating {GENERATED_DIR}"))?;
    for (name, content) in files {
        let path = PathBuf::from(GENERATED_DIR).join(name);
        fs::write(&path, content).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}
