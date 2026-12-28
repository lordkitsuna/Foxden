//! `api-coverage`: regenerate (or `--check`) `docs/api-coverage.md`.
//!
//! The document comes from foxden-api's route tables, so it is produced by the
//! `route_tables` module of foxden-api's integration tests (xtask must not depend on foxden-api: a broken
//! generated model would then break `gen-model` itself).

use anyhow::Result;

use crate::gen_model::Mode;
use crate::named_test::NamedTest;

/// Runs the coverage test, writing the file in `Mode::Write`. Returns the
/// process exit code.
pub fn run(mode: Mode) -> Result<i32> {
    NamedTest {
        package: "foxden-api",
        name: "route_tables::api_coverage_document_is_current",
        update_variable: "UPDATE_API_COVERAGE",
    }
    .run(mode)
}
