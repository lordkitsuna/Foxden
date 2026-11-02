# HISTORY

Sub-step detail moved out of PROGRESS.md (that file stays under ~500 words).
No commit hashes here; `git log --oneline` has them.

## P0.1
- Repo created with PLAN.md, PROGRESS.md, spec and reference sources (by the user).
- Cargo workspace (14 crates, all doc-only stubs; jf-server/xtask print their
  version), `[workspace.lints]` (unsafe deny; unwrap/expect/dbg deny),
  `clippy.toml`, `rustfmt.toml`, `deny.toml` (GPL-2.0-compatible whitelist),
  ADR 0001 + template, `docs/wire-format.md`, `docs/naming-split.md`.
  Phase 2 of PLAN.md re-split into P2.1–P2.9 from the inventory.
- Crate versions pinned in `[workspace.dependencies]`: axum 0.8.9,
  tower-http 0.7.1, tower 0.5.3, tokio-util 0.7.20, sqlx 0.9.0
  (default-features off), leptos 0.8.23 (latest 0.9.0-rc1 is not stable;
  PLAN pins 0.8), tokio 1.54.1, serde 1.0.229, serde_json 1.0.154,
  thiserror 2.0.21, anyhow 1.0.104, tracing 0.1.44, tracing-subscriber
  0.3.23, uuid 1.29.0, chrono 0.4.45.
- `cargo deny check licenses` passed at the time (whitelist warnings only,
  no external deps yet).

## P0.2
- Toolchain: rustc/cargo 1.99.1; targets x86_64-unknown-linux-gnu +
  wasm32-unknown-unknown. Installed into ~/tools: trunk 0.22.1, sqlx-cli
  0.9.0 (`cargo-sqlx`), wasm-bindgen-cli 0.2.130 (must match Cargo.lock;
  trunk uses PATH binaries without downloading), jellyfin-ffmpeg 7.1.4-
  Jellyfin (release tag v7.1.4-3, portable linux64-gpl tarball; no sha256
  asset in the release, so checksum not verified) in ~/tools/jellyfin-ffmpeg.
  `cargo install` binaries go to ~/.cargo/bin (not on PATH) → symlinked
  into ~/tools/bin.
- jf-web is a Leptos 0.8 CSR hello-world (`trunk build` → `dist/` with
  index.html + .wasm); jf-server exposes `pub fn app(web_dir) -> Router`
  serving statics via tower-http `ServeDir` with SPA fallback to
  `index.html` (env: JF_WEB_DIR, JF_BIND) and a `static_files` test.
- P0.2 review (docs commit) superseded the earlier note "lints deny
  unwrap/expect in tests too" by adding clippy.toml
  allow-unwrap-in-tests / allow-expect-in-tests; `Router::oneshot` consumes
  the router (clone in loops) still holds.
- Relicense commit "chore: relicense as GPL-3.0-only (ADR 0002)" by the user
  after P0.2.

## P1.1
- xtask skeleton, two commands in xtask/src/{main,layers,spec_report}.rs:
  `cargo xtask check-layers` (PLAN 3.1 layer table as a const; pure
  `check(graph) -> Vec<Violation>`; graph from cargo_metadata `no_deps()`:
  workspace members, path deps only, normal+build, no dev; xtask exempt;
  jf-server's "everything" excludes jf-model per the plan's jf-model note;
  unknown crate is a violation; exit 1 on violation) and
  `cargo xtask spec-report [spec.json]` (serde_json; pure `report(&Value)`:
  schemas as object/string enum/integer enum/allOf/oneOf/anyOf/other-by-type,
  operations per HTTP method). `.cargo/config.toml` alias `xtask`. 9 tests.

## P1.2
- `cargo xtask gen-model [--check]` generates
  `crates/jf-model/src/generated/enums.rs` (92 string enums, values verbatim)
  from `components.schemas` `type:"string"` + non-empty `enum`, sorted by
  name; `--check` exits 1 on diff, no writes. `string_enum!` macro
  (crates/jf-model/src/manual/string_enum.rs): unit variants + `as_str` /
  `Display` / `FromStr` (case-insensitive; unknown → `Error::UnknownVariant`)
  / serde (exact spec values; unknown → `Error::UnknownVariant`). Generator
  errors on same-variant and case-insensitive duplicate values. jf-model:
  `Error` (thiserror, PartialEq) + tests on AudioSpatialFormat and MediaType.
  All 92 values are plain identifiers (no sanitized variants in the spec);
  59 of 92 enums carry a description.

## P1.3
- `JfGuid(uuid::Uuid)` (manual/guid.rs): serializes 32 lowercase hex, no
  dashes (`Uuid::simple()`); parses N/D/B `{D}`/P `(D)` case-insensitive
  (strip `()` then `Uuid::parse_str`); JSON null → `NIL` (non-Option),
  Option → None; empty string → error; `parse`/`From<Uuid>`/`into_uuid`/
  `is_nil`/`NIL`. `JfDateTime(chrono::DateTime<Utc>)` (manual/datetime.rs):
  serializes `YYYY-MM-DDTHH:MM:SS.` + fraction of 100-ns ticks — full 7
  digits when sub-second < 1 ms, else trailing zeros trimmed — always `Z`;
  parses RFC 3339 (0–9 fraction digits) via `parse_from_rfc3339`, falling
  back to `NaiveDateTime::from_str` for offset-less values → UTC.
  `Error` gained `GuidParse{value,source:uuid::Error}` and
  `DateTimeParse{value,source:chrono::ParseError}` (both PartialEq,
  #[source]). `string_enum!` dropped `#[allow(non_camel_case_types)]`;
  xtask `variant_ident` now uppercases the first char of plain identifiers
  → 60 variants renamed in generated/enums.rs (e.g. `unknown` → `Unknown`);
  `as_str()` keeps spec values verbatim; case-insensitive duplicate check
  unchanged. jf-model deps: chrono, uuid (workspace).
