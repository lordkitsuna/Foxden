# AGENTS.md

Instructions for any coding agent working in this repository.

- Plan and status: `PLAN.md` (phases, sub-steps, architecture rules) and
  `PROGRESS.md` (where work stands, what is next). Read both before starting.
- Wire facts: `docs/wire-format.md`; decisions: `docs/decisions/`.
- Your memory of Rust crates and language features is out of date. Get
  third-party API facts from the crate source on disk
  (`scripts/crate-info <crate>@<version> --src`, then search it), never from
  memory.
- Work through the plan sub-step by sub-step without waiting: when a step
  is done and nothing needs the user's answer, go on to the next (schedule a
  continuation if the session would otherwise stop). Check in at phase ends
  (milestones) and when a decision is genuinely the user's.
- Commit directly to `main` (no feature branches or PRs), one commit per
  finished sub-step, and push.
- Before every commit: `cargo fmt --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `cargo xtask gen-model --check`,
  `cargo xtask check-layers`, `cargo deny check licenses`. jf-db tests need
  `DATABASE_URL` pointing at a PostgreSQL 19 server whose role may create
  databases (`#[sqlx::test]` makes one per test). After changing a
  `query!`/`query_file!` or a migration, run `cargo sqlx prepare --workspace`
  and commit `.sqlx/` (builds without a database use it).

## Rust style (applications)

Follow `STYLE.md` (read it before your first Rust edit in a session; it is
not loaded automatically). Lint-enforced rules are in `Cargo.toml`
`[workspace.lints]`: run `cargo fmt --check` and `cargo clippy --all-targets`
before every commit; new warnings in changed code must be fixed. While
writing code:
- Name a module/file after its main type (`foo.rs` for `Foo`); non-leaf
  modules only declare modules and re-export.
- `use` one module per statement; import types by bare name; call free
  functions as `module::function()`; import traits inside the function that
  needs them unless the file uses them heavily.
- Own or borrow; avoid `Rc`/`Arc` unless the alternative is unreasonably
  complex. Don't clone just to avoid a borrow.
- Named fields, not tuples (except single-field newtypes); newtypes for
  values with different meaning or units.
- `Option` for obvious absence, `Result` with context for recoverable
  failures, `panic!`/`expect` only for bugs and broken invariants.
- Constructors `new` / `try_new` / `from_foo`; conversions `as_`/`to_`/`into_`;
  no abbreviations an outsider wouldn't know.
- Explicit types on `.into()`, `.parse()` and non-obvious `collect()`;
  plain `for` loops over long iterator chains; `format!` to join more than
  two strings.
- After editing, run a style review of `git diff` against `STYLE.md` (job
  text in STYLE.md, last section): hand it to a helper or subagent when one
  is available, otherwise do it yourself. Fix what it reports.

Project notes on the style rules:
- Generated code (`crates/jf-model/src/generated/`) follows the rules where
  the generator can (bare type names, imports); wire DTOs are exempt from
  `struct_excessive_bools` because the Jellyfin API fixes their shape.
- Command modules in `xtask` are named after their subcommand.
