# 0001. Stack and architecture

## Context

We rewrite Jellyfin 10.11.11 (server and web) in Rust. Official clients must
keep working unchanged, so the wire format (JSON field names, enums, IDs,
dates) must match exactly. The reference sources are read-only; the port
reproduces behaviour, never C# structure.

## Decision

HTTP: axum 0.8 + tower-http on tokio, thin handlers. Database: PostgreSQL via
sqlx (tokio, rustls) with our own clean schema under `sqlx migrate`; Jellyfin's
SQLite is imported one-time in Phase 18. Web: Leptos 0.8, client-side rendered
(WASM, trunk), talking only through the public API. Media: a `MediaBackend`
trait tried in order — native Rust, GPU pipeline (Phase 16), then a
jellyfin-ffmpeg subprocess fallback (software-only args, never feature-gated
off). Metadata: local sidecars written by Sonarr/Radarr/Lidarr are the source
of truth; no remote matching by default. License: GPL-3.0-only with a `deny.toml` whitelist (ADR 0002 supersedes the
original GPL-2.0-only choice).

## Consequences

Layers: L0 `foxden-model`/`foxden-core` (no frameworks) → L1 `foxden-naming`/`foxden-probe`/
`foxden-images` → L2 `foxden-db` → L3 `foxden-auth`→`foxden-library`→`foxden-media`→`foxden-providers`
→ L4 `foxden-api` (thin axum) → L5 `foxden-server` (wiring only); `foxden-web` depends on
`foxden-model` only. Dependencies point down, no cycles. Enforced by
`xtask check-layers`.
