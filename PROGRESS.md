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

## Plan
Phases 0–17 in PLAN.md. Current phase: 0 (Bootstrap).

## Done
- Repo created with PLAN.md, PROGRESS.md, spec and reference sources (by the user).

## Next
P0.1: toolchain check and workspace skeleton (see PLAN.md Phase 0).

## Notes / gotchas
- No commit hashes in this file.
