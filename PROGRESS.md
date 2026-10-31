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
Phases 0–17 in PLAN.md. Current phase: 0 (Bootstrap).

## Done
- Repo created with PLAN.md, PROGRESS.md, spec and reference sources (by the user).
- P0.1: cargo workspace (14 crates, all doc-only stubs; jf-server/xtask print
  their version), `[workspace.lints]` (unsafe deny; unwrap/expect/dbg deny),
  `clippy.toml`, `rustfmt.toml`, `deny.toml` (GPL-2.0-compatible whitelist),
  ADR 0001 + template, `docs/wire-format.md`, `docs/naming-split.md`.
  Phase 2 of PLAN.md re-split into P2.1–P2.9 from the inventory.

## Next
P0.2: install missing tools, then jf-web trunk hello-world served by
jf-server (tower-http ServeDir). Missing (from P0.1 scout; cargo-nextest and
cargo-deny are already installed in /usr/sbin):
- `rustup target add wasm32-unknown-unknown`
- `cargo install --locked trunk`
- `cargo install --locked sqlx-cli --no-default-features --features rustls,postgres`
- jellyfin-ffmpeg portable linux64 tarball from its GitHub releases (latest
  7.x — the line 10.11 uses) unpacked to `~/tools/jellyfin-ffmpeg`, with
  `ffmpeg`/`ffprobe` symlinked into `~/tools/bin`
(wasm-bindgen is not needed directly; trunk drives WASM builds.)

## Notes / gotchas
- No commit hashes in this file.
- Toolchain (P0.1): rustc/cargo 1.99.1; only x86_64-unknown-linux-gnu target
  installed; trunk, sqlx-cli, ffmpeg/ffprobe missing.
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
