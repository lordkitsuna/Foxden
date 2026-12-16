# 0007. Web client: server-rendered with Leptos islands

## Context

ADR 0001 chose a client-side rendered Leptos app. That shows nothing until
the whole WASM bundle has loaded, which is slow on weak mobile connections,
and ships code for pages that need no interactivity. No external client
depends on our web interface, so it need not mirror jellyfin-web's
architecture (user decision 2026-11-19).

## Decision

- Leptos 0.8 in islands mode with `leptos_axum`: every page is rendered on
  the server and streamed as HTML; only interactive parts (player, queue,
  menus, forms) are islands that ship WASM. The islands router keeps the
  player and queue alive across navigation.
- Server rendering reads data through the same service functions as the
  API (no HTTP loopback); islands call the public API.
- The layout follows jellyfin-web's overall look, not pixel for pixel.
- A prototype (poster grid, details page, player island) measures page
  weight and first paint on a throttled connection before Phase 15 builds
  on it.

Supersedes the web client part of ADR 0001.

## Consequences

Fast first paint and small downloads; two build targets (server and
WASM); `foxden-web` gains a server-side dependency on the API's services
behind its `ssr` feature.
