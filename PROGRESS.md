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
- Repo created with PLAN.md, PROGRESS.md, spec and reference sources (by the user).
- P0.1: cargo workspace (14 crates, all doc-only stubs; jf-server/xtask print
  their version), `[workspace.lints]` (unsafe deny; unwrap/expect/dbg deny),
  `clippy.toml`, `rustfmt.toml`, `deny.toml` (GPL-2.0-compatible whitelist),
  ADR 0001 + template, `docs/wire-format.md`, `docs/naming-split.md`.
  Phase 2 of PLAN.md re-split into P2.1–P2.9 from the inventory.
- P0.2: toolchain installed (trunk 0.22.1, sqlx-cli 0.9.0, wasm-bindgen-cli
  0.2.130, wasm32-unknown-unknown target, jellyfin-ffmpeg 7.1.4-Jellyfin);
  jf-web is a Leptos 0.8 CSR hello-world (`trunk build` → `dist/` with
  index.html + .wasm); jf-server exposes `pub fn app(web_dir) -> Router`
  serving statics via tower-http `ServeDir` with SPA fallback to
  `index.html` (env: JF_WEB_DIR, JF_BIND) and a `static_files` test.

## Next
P1.1 xtask skeleton (PLAN.md, Phase 1; no codegen): `xtask check-layers`
(enforce the 3.1 layer table with `cargo metadata`, nonzero exit on
violation, unit test on a fake metadata graph) and `xtask spec-report`
(load `spec/jellyfin-openapi-10.11.11.json` with serde_json, list schemas by
kind: object, string enum, int enum, allOf/oneOf).

## Notes / gotchas
- No commit hashes in this file.
- Toolchain (P0.2): rustc/cargo 1.99.1; targets x86_64-unknown-linux-gnu +
  wasm32-unknown-unknown. Installed into ~/tools: trunk 0.22.1, sqlx-cli
  0.9.0 (`cargo-sqlx`), wasm-bindgen-cli 0.2.130 (must match Cargo.lock;
  trunk uses PATH binaries without downloading), jellyfin-ffmpeg 7.1.4-
  Jellyfin (release tag v7.1.4-3, portable linux64-gpl tarball; no sha256
  asset in the release, so checksum not verified) in ~/tools/jellyfin-ffmpeg.
  `cargo install` binaries go to ~/.cargo/bin (not on PATH) → symlinked
  into ~/tools/bin.
- `cargo deny check licenses` FAILED (deny.toml left untouched per plan;
  needs a decision): sync_wrapper 1.0.2 (Apache-2.0-only, via
  axum/axum-core/tower), ryu 1.0.23 (Apache-2.0 OR BSL-1.0, via
  axum→serde_urlencoded), xxhash-rust 0.8.19 (BSL-1.0, via
  leptos→server_fn).
- axum 0.8: `nest_service("")` at the root is rejected ("Nesting at the
  root is no longer supported. Use fallback_service instead."). tower-http
  0.7.1 `ServeDir`: no `append_index`; `append_index_html_on_directories`
  defaults true; `.fallback(ServeFile)` keeps 200 for SPA routes.
- Workspace lints deny unwrap/expect/dbg in tests too → `unwrap_or_else(
  |e| panic!(...))`; `Router::oneshot` consumes the router (clone in loops).
- Crate versions pinned in `[workspace.dependencies]`: axum 0.8.9,
  tower-http 0.7.1, tower 0.5.3, tokio-util 0.7.20, sqlx 0.9.0 (default-features
  off), leptos 0.8.23 (latest 0.9.0-rc1 is not stable; PLAN pins 0.8), tokio
  1.54.1, serde 1.0.229, serde_json 1.0.154, thiserror 2.0.21, anyhow 1.0.104,
  tracing 0.1.44, tracing-subscriber 0.3.23, uuid 1.29.0, chrono 0.4.45.
- `cargo deny check licenses` passes (whitelist warnings only, no deps yet);
  Cargo.lock committed (empty of external deps for now).
- crates.io API needs a User-Agent header (`curl -A ...`); `cargo info` hides
  deactivated features.
- NamingOptions.cs is 913 lines → P2.2 is the one oversized sub-step (data tables).
