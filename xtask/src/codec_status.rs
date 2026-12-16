//! `codec-status`: regenerate (or `--check`) `docs/codec-status.md`.
//!
//! The document comes from the conformance harness (ADR 0040), so it is
//! produced by the `codec_status` module of foxden-media's integration tests,
//! as `api-coverage` is by foxden-api's. Both need jellyfin-ffmpeg
//! (`JELLYFIN_FFMPEG_DIR`); without it the test skips and nothing is
//! written.

use std::process::Command;

use anyhow::Context;
use anyhow::Result;

use crate::gen_model::Mode;

/// Runs the status test, writing the file in `Mode::Write`. Returns the
/// process exit code.
pub fn run(mode: Mode) -> Result<i32> {
    let mut command = Command::new(env!("CARGO"));
    command.args([
        "test",
        "--quiet",
        "-p",
        "foxden-media",
        "--test",
        "integration",
        "--",
        "codec_status::codec_status_document_is_current",
    ]);
    if mode == Mode::Write {
        command.env("UPDATE_CODEC_STATUS", "1");
    }
    let status = command.status().context("running cargo test")?;
    Ok(status.code().unwrap_or(1))
}
