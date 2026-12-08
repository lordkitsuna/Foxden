# 0032. Web client layout: one crate, two features, pages over the API router

## Context

ADR 0007 chose server-rendered pages with Leptos islands and asked a
prototype (P15.3) to settle the crate layout. It also said server
rendering would read data "through the same service functions as the API
(no HTTP loopback)". Those reads (visibility, user data, DTO fields)
live inside jf-api's handlers, behind its extractors; calling them from
jf-web would need a second, parallel API surface and would put jf-web
above jf-api in the layer table.

## Decision

- `jf-web` is one library crate with two features. `ssr` (enabled by
  jf-server) holds the pages and an axum router; `hydrate` holds the WASM
  entry (`hydrate()`, then Leptos's island loader). The WASM is built by
  `cargo xtask web-build`: `cargo rustc --crate-type cdylib` for
  `wasm32-unknown-unknown` (release), `wasm-bindgen --target web`, and
  `wasm-opt -Oz` when it is installed. No trunk, no cargo-leptos; host
  builds never produce a cdylib.
- Pages are axum handlers that fetch their data first, then render a
  Leptos view to HTML with Leptos's island hydration script. The islands
  router (client navigation that keeps the player alive) comes with the
  app shell in P15.4.
- Pages read data by calling the API router in process (a tower
  `oneshot`, the browser's token in the `Authorization` header and the
  browser request's extensions, so the client origin is the browser's)
  and decode `jf-model` DTOs. Authentication, visibility and DTO shape are
  exactly what every client gets, there is one code path to test, and
  `jf-web` keeps depending on `jf-model` only (layer table unchanged).
  The cost is a JSON encode and decode per call; P15.3 measures it. This
  replaces ADR 0007's "service functions" line.
- Sign-in is a plain form posted to the web router, which authenticates
  in process (`/Users/AuthenticateByName`) and keeps the token in an
  `HttpOnly`, `SameSite=Lax` cookie; pages read it from there. An island
  that calls the API gets the token as a prop.
- During the prototype the client lives under `/rs/web/`, so `/web/`
  keeps serving static files (jellyfin-web, for instance); P15.4 decides
  the final address.

## Consequences

jf-server depends on `jf-web` with `ssr` and nests its router; the WASM
package is a build artefact served from a site folder
(`--web-site-dir`). Page handlers cannot reach anything the public API
does not offer, which keeps the web client honest but means a page
needing a new read gets a new (possibly `/rs/`) endpoint first.
