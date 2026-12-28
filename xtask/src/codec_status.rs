//! `codec-status`: regenerate (or `--check`) `docs/codec-status.md`.
//!
//! The document comes from the conformance harness (ADR 0040), so it is
//! produced by the `codec_status` module of foxden-media's integration tests,
//! as `api-coverage` is by foxden-api's. Both need jellyfin-ffmpeg
//! (`JELLYFIN_FFMPEG_DIR`): the test skips without it, so this command
//! refuses to run then instead of passing (or writing) nothing.

use std::path::PathBuf;

use anyhow::Result;
use anyhow::bail;

use crate::gen_model::Mode;
use crate::named_test::NamedTest;

/// Runs the status test, writing the file in `Mode::Write`. Returns the
/// process exit code.
///
/// # Errors
/// `JELLYFIN_FFMPEG_DIR` names no folder with `ffmpeg` (the test would
/// skip), or cargo cannot run.
pub fn run(mode: Mode) -> Result<i32> {
    let ffmpeg =
        std::env::var_os("JELLYFIN_FFMPEG_DIR").map(|dir| PathBuf::from(dir).join("ffmpeg"));
    if !ffmpeg.is_some_and(|ffmpeg| ffmpeg.exists()) {
        bail!(
            "codec-status needs jellyfin-ffmpeg: set JELLYFIN_FFMPEG_DIR to the folder holding its ffmpeg"
        );
    }
    NamedTest {
        package: "foxden-media",
        name: "codec_status::codec_status_document_is_current",
        update_variable: "UPDATE_CODEC_STATUS",
    }
    .run(mode)
}
