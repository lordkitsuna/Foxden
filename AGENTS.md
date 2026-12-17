# AGENTS.md

Instructions for any coding agent working in this repository.

Foxden rewrites Jellyfin 10.11.11 (server and web) in Rust, wire
compatible with existing clients: axum 0.8, PostgreSQL 19 via sqlx, Leptos
islands. Fixed decisions: PLAN.md section 1.

## Files and when to read them

- `PROGRESS.md`: State and Next. Read at the start of every session.
- `PLAN.md`: find headings with `grep -n '^#' PLAN.md` and read only the
  section for the current step; section 3 (architecture, layers, design
  and performance rules) applies always.
- `STYLE.md`: before the first code edit of a session, and for the review
  before each commit.
- `docs/pitfalls.md`: search it for your area before starting there.
- `docs/wire-format.md` (wire facts), `docs/decisions/` (ADRs),
  `docs/api-coverage.md`, `docs/arr-layout.md`: search when the step
  touches them.
- `docs/dev-environment.md`: when a tool, the database or ffmpeg is
  missing (the container can be replaced).
- `HISTORY.md`: append-only record of finished steps; search, don't read.
- `spec/jellyfin-openapi-10.11.11.json`: the API contract.
  `spec/rustpiped-openapi-2026-12-11.json`: rustpiped's `/x` routes
  (remote channels, ADR 0010), as rustpiped published them.
  `reference/server`, `reference/web`: the C# sources (gitignored, placed
  by the user).

Crates (layer in brackets; dependencies only point down, `cargo xtask
check-layers`): `foxden-core` (L0 domain types), `foxden-model` (L0 wire DTOs
generated from the spec), `foxden-naming` (L1 *arr file layout), `foxden-probe` (L1
native probing and demuxing, replaces ffprobe), `foxden-images` (L1), `foxden-ass` (L1 ASS
subtitle model and layout, shared by foxden-web and burn-in), `foxden-os` (L1
Linux facilities: background priority, no-ops elsewhere), `foxden-sync-play`
(L1 SyncPlay groups without I/O), `foxden-db` (L2 sqlx),
`foxden-auth`, `foxden-library`, `foxden-media`, `foxden-providers` (L3), `foxden-api` (L4 axum
routers), `foxden-server` (L5 wiring), `foxden-web` (Leptos client), `xtask`
(codegen and checks), `foxden-test-database` (test support: a fresh
database per test), `examples/notifier` (an example plugin: an outside
program on the public API, depending on no internal crate).

## Session memory

Conversations get compacted and lose detail; these files don't. All live
in `.agent-tmp/` (gitignored), so they survive restarts but never reach a
commit.
- `TASK.md`: at the start of a session, copy the instructions that started
  it (the user's message or the scheduled prompt) word for word. Never
  edit it afterwards.
- `WORK.md`: working memory for the current step: goal, checklist with
  status, facts the step depends on, files touched, background jobs, things
  not to touch, next action. Update it at each milestone by editing only the
  lines that changed. After the step's commit, replace the whole file with
  one line naming the step and its commit hash.
- `FINDINGS.md`: research notes (source code read, what was confirmed and
  what only inferred). Move lasting conclusions into `docs/` in the step's
  commit; discard the rest when the step is done.
- After a compaction, read `WORK.md`, then `TASK.md`, before anything else.
  If they and the summary disagree, write a resume note in `WORK.md` and ask
  the user instead of guessing.
- At the start of a session with uncommitted changes, compare them with
  `WORK.md` to see where the work stopped.

## Workflow

- Your memory of Rust crates and language features is out of date. Get
  third-party API facts from the crate source on disk
  (`scripts/crate-info <crate>@<version> --src`, then search it), never from
  memory.
- Work through the plan sub-step by sub-step without waiting: when a step
  is done and nothing needs the user's answer, go on to the next (schedule a
  continuation if the session would otherwise stop). Check in at phase ends
  (milestones) and when a decision is genuinely the user's.
- Commit directly to `main` (no feature branches or PRs), one commit per
  finished sub-step, and push. The same commit appends the step's entry to
  `HISTORY.md` (what was built, notable choices, anything installed),
  rewrites `PROGRESS.md` (State and Next only, no history, no commit
  hashes), and adds anything learned that will still matter to `docs/`.
- Before every commit: `cargo fmt --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `cargo xtask gen-model --check`,
  `cargo xtask api-coverage --check`, `cargo xtask check-layers`,
  `cargo deny check licenses`, `cargo sqlx prepare --workspace --check`,
  and for the web client's islands `cargo clippy -p foxden-web --features
  hydrate --target wasm32-unknown-unknown -- -D warnings`.
  Advisory, never blocking (user decision 2026-12-10): `cargo clippy -p
  <changed crates> --all-targets -- -W clippy::too_many_lines` lists
  functions past 100 lines; look at new ones, and split only where it
  reads better (STYLE.md [Modules]).
  Database tests need
  `DATABASE_URL` pointing at a PostgreSQL 19 server whose role may create
  databases: `#[foxden_test_database::test]` (not `#[sqlx::test]`) copies a
  migrated template into a database per test. After changing a
  `query!`/`query_file!` or a migration, run `cargo sqlx prepare --workspace`
  and commit `.sqlx/` (builds without a database use it).

Never: force-push, rewrite pushed history, print API keys or tokens,
use the user's email address anywhere, change connection strings, secrets
or `.env` files, or work around a blocked download or permission (report
it instead). End commit messages with the attribution lines the session
supplies.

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
- Before each commit, review the staged diff against `STYLE.md` yourself,
  a few files at a time (the job text is STYLE.md's last section); clippy
  cannot check everything the guide asks for. Fix what it finds.

Project notes on the style rules:
- Generated code (`crates/foxden-model/src/generated/`) follows the rules where
  the generator can (bare type names, imports); wire DTOs are exempt from
  `struct_excessive_bools` because the Jellyfin API fixes their shape.
- Command modules in `xtask` are named after their subcommand.
- Integration tests are one program per crate: `tests/integration/main.rs`
  declares a module per file (a new test file needs its `mod` line there;
  shared helpers are `crate::common`). Run one file's tests with
  `cargo test -p <crate> --test integration <module>::`.
- Endpoints are added by putting rows into a controller's route table
  (`ApiRoute`, listed in `foxden_api::ROUTE_TABLES`); a test checks every row
  against the OpenAPI spec, then run `cargo xtask api-coverage`.
- Our own `/foxden/` routes (`FOXDEN_ROUTE_TABLES`) each need a `FoxdenDoc` row in
  the file's `*_DOCS` table (`FOXDEN_DOC_TABLES`), their body and answer
  types deriving `schemars::JsonSchema`; then run `cargo xtask
  foxden-openapi`, which rewrites `docs/foxden-openapi.json` (a test fails
  while it is stale or a route has no row).
- `crates/foxden-core/src/diacritics_table.rs` is generated by
  `scripts/gen-diacritics.py` from Diacritics.NET at the 4.0.17 state; run
  `cargo fmt` after regenerating.
- `crates/foxden-core/src/mime_types_table.rs` is generated by
  `scripts/gen-mime-types.py` from khellang/MimeTypes at 2.5.2 (the
  package Jellyfin 10.11.11 uses); run `cargo fmt` after regenerating.
- `docs/codec-status.md` is generated from the codec conformance harness
  (ADR 0040) by `cargo xtask codec-status` (needs jellyfin-ffmpeg); foxden-media's
  `codec_status` test fails when it is out of date, and foxden-audio's when a codec
  in `foxden_audio::is_enabled` does not pass there.
- `crates/foxden-web/strings/*.json` and `crates/foxden-web/src/translation_table.rs`
  are generated by `scripts/gen-web-strings.py` from jellyfin-web
  v10.11.11's translations (`reference/web`), keeping the keys listed in
  `crates/foxden-web/strings/keys.txt` (and turning "Jellyfin" into
  "Foxden"); add a key there and run it again,
  then `cargo fmt`.
