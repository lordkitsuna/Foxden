//! One integration test that checks a generated document, or rewrites it
//! when its `UPDATE_*` variable is set.
//!
//! A name filter that matches no test makes `cargo test` run nothing and
//! succeed, so a renamed test would turn `--check` into a pass and the
//! write mode into a no-op. The test is therefore listed first by its full
//! name (`--exact`), and a missing test is an error.

use std::process::Command;
use std::process::Stdio;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;

use crate::gen_model::Mode;

/// A test in a package's `integration` test program.
pub struct NamedTest {
    /// The package (`-p`).
    pub package: &'static str,
    /// The test's full path in the program (`module::function`).
    pub name: &'static str,
    /// The variable that makes the test write its document (`Mode::Write`).
    pub update_variable: &'static str,
}

impl NamedTest {
    /// Runs the test, writing its document in `Mode::Write`. Returns the
    /// process exit code.
    ///
    /// # Errors
    /// The program has no test of that name, or cargo cannot run.
    pub fn run(&self, mode: Mode) -> Result<i32> {
        let listed = self
            .command()
            .args(["--list", "--exact", self.name])
            .stderr(Stdio::inherit())
            .output()
            .context("listing the tests with cargo test")?;
        if !listed.status.success() {
            return Ok(listed.status.code().unwrap_or(1));
        }
        let stdout = String::from_utf8_lossy(&listed.stdout);
        if count_listed(&stdout, self.name) != 1 {
            bail!(
                "{}'s integration tests have no test `{}`: was it renamed? Update xtask too",
                self.package,
                self.name
            );
        }
        let mut command = self.command();
        // `--include-ignored`: an `#[ignore]` would otherwise make it pass
        // without running as well.
        command.args(["--exact", "--include-ignored", self.name]);
        if mode == Mode::Write {
            command.env(self.update_variable, "1");
        }
        let status = command.status().context("running cargo test")?;
        Ok(status.code().unwrap_or(1))
    }

    /// `cargo test` on the package's integration program, up to the `--`
    /// before the test harness's arguments.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO"));
        command.args([
            "test",
            "--quiet",
            "-p",
            self.package,
            "--test",
            "integration",
            "--",
        ]);
        command
    }
}

/// How many lines of libtest's `--list` output name the test `name`
/// (`<name>: test`, the same with or without `--quiet`).
fn count_listed(list: &str, name: &str) -> usize {
    let mut count = 0;
    for line in list.lines() {
        if line.strip_suffix(": test") == Some(name) {
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::count_listed;

    #[test]
    fn counts_only_the_exact_test() {
        let list = "route_tables::api_coverage_document_is_current: test\n\
                    route_tables::api_coverage_document_is_current_too: test\n\
                    \n\
                    2 tests, 0 benchmarks\n";
        assert_eq!(
            count_listed(list, "route_tables::api_coverage_document_is_current"),
            1,
            "one exact line"
        );
        assert_eq!(
            count_listed("\n0 tests, 0 benchmarks\n", "route_tables::gone"),
            0,
            "a renamed test lists nothing"
        );
    }
}
