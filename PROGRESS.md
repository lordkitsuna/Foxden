# PROGRESS

## Goal
Rewrite Jellyfin 10.11.11 (server + web) in Rust: wire-compatible API, axum
0.8 + tower-http, Postgres/sqlx, Leptos CSR web client, native media with an ffmpeg
subprocess fallback. Full decisions: PLAN.md section 1.

## Context
- Reference sources (read-only, gitignored): `reference/server`, `reference/web`.
- API contract: `spec/jellyfin-openapi-10.11.11.json`.
- Architecture, design and performance rules: PLAN.md section 3 (apply always).
- Plan and sub-step list: PLAN.md section 5 (read only the phase you need).
- Wire facts: `docs/wire-format.md`; naming inventory/split: `docs/naming-split.md`.

## Plan
Phases 0–19 in PLAN.md. Current phase: 1 (Wire model).

## Done
- P0.1: workspace bootstrap (14 crates, lints, deny.toml, ADR 0001, docs).
- P0.2: toolchain + Leptos hello-world jf-web served by jf-server (details: HISTORY.md).
- P1.1: xtask skeleton, two commands in xtask/src/{main,layers,spec_report}.rs:
  `cargo xtask check-layers` (PLAN 3.1 layer table as a const; pure
  `check(graph) -> Vec<Violation>`; graph from cargo_metadata `no_deps()`:
  workspace members, path deps only, normal+build, no dev; xtask exempt;
  jf-server's "everything" excludes jf-model per the plan's jf-model note;
  unknown crate is a violation; exit 1 on violation) and
  `cargo xtask spec-report [spec.json]` (serde_json; pure `report(&Value)`:
  schemas as object/string enum/integer enum/allOf/oneOf/anyOf/other-by-type,
  operations per HTTP method). `.cargo/config.toml` alias `xtask`. 9 tests.

## Next
P1.2 `xtask gen-model` (PLAN.md Phase 1): generate string enums into
`crates/jf-model/src/generated/`. Spec facts (spec-report): 357 schemas =
261 object + 92 string enum + 4 oneOf; 0 integer enum, 0 allOf/anyOf; enums
are plain `{"type":"string","enum":[...]}` (e.g. AudioSpatialFormat), no
nullable-enum seen. Open: unknown-variant handling — check
`reference/server/src/Jellyfin.Extensions/Json/Converters/
JsonDefaultStringEnumConverter*.cs`.

## Notes / gotchas
- No commit hashes in this file; P0.1/P0.2 history in HISTORY.md.
- Toolchain: rustc/cargo 1.99.1; targets x86_64 + wasm32-unknown-unknown;
  trunk/sqlx-cli/wasm-bindgen-cli/jellyfin-ffmpeg under ~/tools (HISTORY.md).
- `cargo deny check licenses` FAILED (needs a decision): sync_wrapper 1.0.2
  (Apache-2.0-only), ryu 1.0.23 (Apache-2.0 OR BSL-1.0), xxhash-rust 0.8.19
  (BSL-1.0), all via axum/tower/leptos; deny.toml untouched per plan.
- axum 0.8: `nest_service("")` at root rejected → use fallback_service.
  tower-http 0.7.1 ServeDir: no append_index;
  append_index_html_on_directories defaults true.
- clippy.toml: allow-unwrap-in-tests / allow-expect-in-tests = true (unit
  tests may unwrap); too-many-lines-threshold = 60.
- Workspace deps added in P1.1: cargo_metadata 0.23.1; xtask deps anyhow,
  serde_json, cargo_metadata (workspace = true).
- NamingOptions.cs is 913 lines → P2.2 is the one oversized sub-step.
- crates.io API needs a User-Agent header (`curl -A ...`).
