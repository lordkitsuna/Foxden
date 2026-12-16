//! `foxden-openapi`: regenerate (or `--check`) `docs/foxden-openapi.json`, the
//! description of our `/foxden/` routes (PLAN P20.8).
//!
//! The document comes from foxden-api's route tables, so it is produced by the
//! `route_tables` module of foxden-api's integration tests (xtask must not depend on foxden-api: a broken
//! generated model would then break `gen-model` itself).

use std::process::Command;

use anyhow::Context;
use anyhow::Result;

use crate::gen_model::Mode;

/// Runs the document test, writing the file in `Mode::Write`. Returns the
/// process exit code.
pub fn run(mode: Mode) -> Result<i32> {
    let mut command = Command::new(env!("CARGO"));
    command.args([
        "test",
        "--quiet",
        "-p",
        "foxden-api",
        "--test",
        "integration",
        "--",
        "route_tables::foxden_openapi_document_is_current",
    ]);
    if mode == Mode::Write {
        command.env("UPDATE_FOXDEN_OPENAPI", "1");
    }
    let status = command.status().context("running cargo test")?;
    Ok(status.code().unwrap_or(1))
}
