# Architecture

Foxden's fixed decisions, its workspace layout, and the rules every
change follows. Code comments and ADRs cite these sections by number
(`docs/architecture.md` section 3.1, ...). The reasons behind single
choices are in `docs/decisions/`.

## 1. Goal and fixed decisions

Foxden rewrites the Jellyfin server (C#) and jellyfin-web (JS/TS) as one
Rust project. These decisions are settled: a pull request does not reopen
them (open an issue to discuss one).

- **Reference version:** Jellyfin **v10.11.11** (server and web). Sources are in
  `reference/server` and `reference/web` (gitignored, read-only). Never edit them.
- **API:** wire-compatible with Jellyfin 10.11 so the official clients (Android,
  iOS, Android TV, Kodi, Infuse, Findroid...) work. The contract is
  `spec/jellyfin-openapi-10.11.11.json`. Paths, query names, JSON field names
  (PascalCase), enum strings and status codes must match it.
- **HTTP server:** **axum 0.8** + **tower-http** (CORS, compression, tracing,
  timeouts, `ServeDir`/`ServeFile` with range requests) on tokio. Route handlers
  stay thin: extract → call → serialize. Logic that needs only the database,
  the configuration or an outside service lives in a service crate and takes
  what it uses; code that coordinates several parts of the running server
  through `AppState` may stay in `foxden-api` (ADR 0072). Shared state is one
  `AppState` (Arc) holding the `PgPool` and services. axum 0.8 path syntax is `/{id}` and `/{*rest}`, never
  `/:id`. Jellyfin routes are case-insensitive (clients send
  `/Users/...` and `/users/...`): match literal segments case-insensitively
  without lowercasing parameter values such as genre or artist names (never
  duplicate routes per casing).
- **Database:** PostgreSQL **19** (the current stable major; GA 2026-11-19)
  via **sqlx** (tokio, rustls). Features may rely on 19; no ICU-specific
  collations (dev builds may lack ICU). Our own clean schema,
  managed by `sqlx migrate` (files in `crates/foxden-db/migrations`). Use the
  `query!`/`query_as!` macros with offline data (`.sqlx/` committed, refreshed by
  `cargo sqlx prepare --workspace`). A one-time importer reads Jellyfin's
  `jellyfin.db` (SQLite), `foxden import` (ADR 0059).
- **Item IDs:** the same scheme as Jellyfin (MD5 over type name + path, see
  `LibraryManager.GetNewItemId`), so the importer and clients see stable IDs.
- **Media:** everything behind a `MediaBackend` trait in `foxden-media`. For each
  job the server tries backends in order and uses the first that can do it:
  1. **Native Rust:** probing, remux/HLS packaging (fMP4 and TS), subtitle
     extraction/conversion, images, audio decode/encode.
  2. **GPU pipeline:** Vulkan Video decode → libplacebo (scale,
     colour, HDR tone mapping, subtitle overlay) → Vulkan Video encode, all on
     the GPU. One code path for AMD, Intel and NVIDIA. We never port the
     VAAPI/QSV/NVENC/AMF branches of `EncodingHelper`.
  3. **jellyfin-ffmpeg subprocess** (never linked), software-only arguments.
     It covers what 1 and 2 can't: no Vulkan Video device, legacy codecs
     (MPEG-2, VC-1, MPEG-4 ASP, VP8), TrueHD, and any codec not yet native.
  - **Fallback policy:** server setting `Transcoding.FallbackPolicy` =
    `Ffmpeg` (default) or `Fail` (opt-in, admin only). The ffmpeg backend is
    always compiled in; there is no build or config path that disables it by
    accident. `Fail` refuses the job with a clear error, and PlaybackInfo
    reports the source as not transcodable so clients can show why. With
    `Ffmpeg` and no ffmpeg binary found, the server starts but logs a loud
    warning and shows it on the dashboard.
  - Each backend reports per job *why* it declined (logged at debug), so "why
    did this use ffmpeg?" is always answerable.
- **Metadata: local sidecars are the source of truth.** The default assumes a
  manager such as Sonarr/Radarr/Lidarr has already matched every file and
  written Kodi-style metadata next to the media: `tvshow.nfo`, `season.nfo`,
  per-episode `<name>.nfo`, `movie.nfo` / `<name>.nfo`, `artist.nfo`,
  `album.nfo`, plus local artwork (`poster.jpg`, `fanart.jpg`, `banner.jpg`,
  `clearlogo.png`, `seasonNN-poster.jpg`, `<name>-thumb.jpg`). For music,
  embedded tags (incl. MusicBrainz IDs) are the source of truth.
  - **No server-side matching, ever (ADR 0060).** There are no remote
    metadata providers (TMDB, MusicBrainz, OMDb...), not even opt-in, and
    no Identify flow: the *arr manager does the matching.
  - **Identity comes from the NFO:** `<uniqueid>` (tvdb/tmdb/imdb...),
    `<season>`, `<episode>`. NFO numbering always wins (this fixes anime
    absolute-numbering mismatches).
  - **File naming follows the *arr layout, not Emby.Naming** (ADR 0003):
    `foxden-naming` pairs sidecars with videos the way the *arr Kodi metadata
    writes them, finds extras folders, and only without an NFO parses names
    with a small parser for common Sonarr/Radarr formats. One video file
    per item: no multi-part stacks, stub files or 3D filename tags. A
    file named as the item's with ` - {name}` at the end is another
    version of it, as Denkeeper names them (ADR 0080).
  - **Read-only:** the server never writes NFOs or artwork into media folders
    (the manager owns them). User edits from the metadata editor are stored in
    the database as field overrides with locks; re-reading an NFO never
    overwrites a locked field.
  - **Ignored NFO fields:** `<watched>`, `<playcount>`, `<lastplayed>`,
    `<resume>` never touch user data (Sonarr writes `<watched>false</watched>`
    into every file). `<fileinfo>/<streamdetails>` is ignored; the native probe
    is the truth for streams.
  - **Remote URLs inside NFOs** (`<thumb>`, actor thumbs): fetched on first
    request into the image cache (setting `Metadata.FetchNfoImageUrls`, default
    on). This only downloads what the NFO points at; it is not matching.
  - **Unmatched items** (no NFO, no embedded tags) still appear, titled from the
    filename, and are listed in a dashboard report so the user can fix them in
    their manager.
- **Web client (ADR 0007):** Leptos 0.8 in **islands mode** with
  `leptos_axum`, in `crates/foxden-web`: pages are rendered on the server and
  streamed as HTML; only interactive parts (player, queue, menus, forms) are
  WASM islands; the islands router keeps them alive across navigation.
  Pages read data by calling the API router in process (ADR 0032); islands call
  the public API (`foxden-model` DTOs). The layout follows jellyfin-web's look
  (not pixel for pixel). UI strings are reused from
  `reference/web/src/strings/*.json`.
- **Scope:** movies, TV and music libraries, remote channels (ADR 0010),
  SyncPlay, plugins as separate processes (ADR 0061: .NET plugins can't
  run, none run in-process), LDAP and OIDC sign-in. Not planned: DLNA
  (dropped upstream too), Live TV (ADR 0030), books and photos (ADR 0068).
- **License:** GPL-3.0-only (derived from Jellyfin; matches the server's
  declared `GPL-3.0-only` package licence and jellyfin-web's
  `GPL-2.0-or-later`; ADR 0002). `deny.toml` allows only GPL-3.0-compatible
  licences: MIT, BSD-2/3, ISC, Zlib, Unicode-3.0, Unicode-DFS-2016, MPL-2.0,
  CC0, BSL-1.0, Apache-2.0 (incl. `WITH LLVM-exception`), GPL-3.0, LGPL-2.1+/
  LGPL-3.0, and dual licences where one option qualifies. Not allowed:
  GPL-2.0-only, AGPL, SSPL, BUSL and other non-free or GPLv3-incompatible
  licences.
- **Rust:** stable, edition 2024, `cargo clippy -- -D warnings`, `cargo fmt`,
  `cargo test`. Errors: `thiserror` in libraries, `anyhow` only in
  binaries/xtask. Logging: `tracing`.

## 2. Workspace layout

```
Cargo.toml            workspace, shared [workspace.dependencies]
crates/
  foxden-model/    API DTOs + enums (generated from the spec by xtask) + wire helpers
  foxden-core/     config, paths, errors, ids (GUID "N" format, ticks), shared traits
  foxden-naming/   *arr file layout: sidecar pairing, extras, no-NFO fallback parser
  foxden-db/       sqlx Postgres: migrations, repositories
  foxden-library/  library folders, resolvers, item tree, scanner, user data
  foxden-probe/    native media probing (replaces ffprobe)
  foxden-media/    MediaBackend trait, stream decisions (DLNA StreamBuilder port),
               HLS packager, subtitle conversion, ffmpeg fallback, job manager
  foxden-images/   image processing and cache (replaces Jellyfin.Drawing.Skia)
  foxden-audio/    native audio codecs behind AudioDecoder/AudioEncoder, signal
               comparison for the conformance harness (ADR 0040)
  foxden-gpu/      Vulkan Video decode/encode + libplacebo stage
  foxden-placebo-sys/ libplacebo FFI bindings
  foxden-providers/ metadata refresh pipeline, MetadataProvider trait, editor
               overrides; local providers only, ADR 0060 (NFO reading itself
               lives in foxden-library::metadata)
  foxden-auth/     users, passwords, tokens, auth header, sessions
  foxden-api/      axum routers (thin), extractors (auth), error mapping, in
               a folder per area: http (routing, extractors, errors), state
               (AppState), config, dto, users, items, library, images,
               playback, hls, subtitles, sessions, events, sync_play,
               rustpiped, tasks, system
  foxden-server/   the binary: wiring, startup, scheduled tasks, WebSocket
  foxden-web/      Leptos islands web client (SSR + WASM islands); checks/ holds
               its browser checks (`cargo xtask web-check`)
  foxden-ass/      ASS subtitle model and layout (web client and burn-in)
  foxden-os/       Linux facilities: background priority, Landlock, I/O hints
  foxden-sync-play/ SyncPlay groups without I/O
  foxden-import/   the Jellyfin importer (`foxden import`)
  foxden-test-*/   test support: a database per test, LDAP and OIDC servers
xtask/         codegen (spec → foxden-model), helper commands
spec/          OpenAPI spec (committed)
docs/          wire-format.md, decisions (ADRs), pitfalls, guides
reference/     C# and web sources (gitignored)
testdata/      media fixtures and test vectors
scripts/       fixture generators, measurements, helpers
examples/      notifier: an example plugin on the public API
```

## 3. Architecture and quality rules

These apply to every change. A port reproduces Jellyfin's *behaviour* (what
clients see, what the tests check), never its C# *structure*.

### 3.1 Layers (dependencies only point down; no cycles)

| Layer | Crates | May depend on |
|---|---|---|
| L0 | `foxden-model` (wire DTOs), `foxden-core` (domain types, ids, errors, config, traits) | nothing internal; no axum, sqlx or tokio-runtime code in either |
| L1 | `foxden-naming`, `foxden-probe`, `foxden-images`, `foxden-audio`, `foxden-sync-play` (pure/leaf); `foxden-placebo-sys` (FFI, no internal deps); `foxden-gpu`; `foxden-ass` (ASS rendering, no internal deps); `foxden-os` (Linux facilities, no internal deps) | `foxden-core`; `foxden-gpu` also `foxden-placebo-sys` |
| L2 | `foxden-db` | `foxden-core` |
| L3 | `foxden-auth`, `foxden-library`, `foxden-media`, `foxden-providers` (services), `foxden-import` (Jellyfin importer) | L0–L2, and earlier L3 crates in this order: auth → library → media → providers → import |
| L4 | `foxden-api` (axum) | everything above |
| L5 | `foxden-server` (wiring only) | everything except foxden-model |
| web | `foxden-web` | `foxden-model` and `foxden-ass` (+ wasm crates) |

- `foxden-model` is used only by `foxden-api` and `foxden-web`. Services and the DB use
  domain types from `foxden-core`; `foxden-api/src/dto/` maps domain ↔ wire. This keeps
  the domain clean while the wire stays Jellyfin-shaped.
- `cargo xtask check-layers` enforces this table with `cargo metadata`; run it
  before every commit.

### 3.2 Design rules
- **No class hierarchies:** C# inheritance becomes enums + composition, e.g.
  `BaseItem` (2.7K lines) → `Item { common: ItemCommon, kind: ItemKind }`.
- **Split god classes by responsibility** into small modules:
  `LibraryManager` (3.4K), `BaseItemRepository` (2.7K), `DtoService` (1.5K),
  `EncodingHelper` (8.1K). Port the behaviour, not the C# shape.
- **Logic out of the API crate (ADR 0072):** give a service crate what a
  piece of logic uses (the database, settings values, a client), not
  `AppState`. Keep in `foxden-api` only what coordinates several server
  parts (sessions, events, jobs and sockets together). Move existing code
  across when it is next worked on.
- **No DI container:** services are plain structs built explicitly in
  `foxden-server` and shared through one `Arc<AppState>`. Traits only where there
  are two or more implementations or an IO test seam (`MediaBackend`,
  `MetadataProvider`, `ImageProcessor`), not "one interface per class".
- **Small units:** source files ≤ ~400 lines, functions ≤ ~60 lines. Split into
  modules instead. This also keeps every read and edit cheap.
  Files under `crates/foxden-model/src/generated/` are machine-generated and exempt
  from the file line limit.
- **Errors:** one `thiserror` enum per crate; HTTP status mapping happens in one
  place in `foxden-api`. No panics on request paths: clippy `unwrap_used` is denied
  outside tests, and `expect("why this cannot fail")` is only for broken
  invariants (STYLE.md [Errors]).
- **Code style:** `STYLE.md` (application rules condensed from the Google Rust
  style guide). Lint-enforced rules live in `[workspace.lints]`; the rest are
  checked by a style review of the diff before each commit (`AGENTS.md`).
- **Async:** tokio. CPU-heavy work (image resize, hashing, large parses) goes
  through `spawn_blocking` or a rayon pool. Background tasks take a
  `CancellationToken` and are owned by a task supervisor for graceful shutdown;
  no unowned `tokio::spawn`.
- **Backends:** the GPU pipeline is a cargo feature `vulkan` (default on) so
  builds for machines without Vulkan headers still work; the ffmpeg backend is
  never feature-gated (see the fallback policy in section 1).
- **Codec crates are wrapped:** every third-party decoder/encoder sits behind our
  own `AudioDecoder` / `AudioEncoder` / `VideoDecoder` traits in one module each,
  so replacing a crate touches one file. A codec is enabled only after it passes
  the conformance harness: official test vectors where they exist,
  otherwise comparison against jellyfin-ffmpeg output (PSNR/SNR floor), plus
  an encoder round-trip quality floor. Until then the job falls through to the
  next backend.
- **Unsafe:** `unsafe_code = "deny"` workspace-wide. Only FFI crates may allow
  it locally, each with an ADR: `foxden-placebo-sys` (libplacebo, LGPL-2.1+, linked
  as a system library), the Vulkan Video module in `foxden-gpu`,
  libwebp's encoder in `foxden-images` (ADR 0077), the `ioprio_set`
  call in `foxden-os`'s thread priorities (ADR 0082), and glibc's
  `mallinfo2` and `malloc_trim` in `foxden-os`'s heap trim (ADR 0084).
- **Decisions are recorded:** every deliberate change from Jellyfin's design
  gets a short ADR in `docs/decisions/NNNN-title.md` (context, decision,
  consequence; ≤ 200 words) so it is not argued again.

### 3.3 Performance rules (all invisible to clients)
- **Database:** normalised schema with foreign keys and real indexes; ancestors
  as a closure table; search on a diacritic-free `clean_name` served by
  `pg_trgm` indexes (ADR 0004 revision).
- **No N+1 queries:** a list endpoint runs a bounded number of queries
  regardless of page size. The DTO builder batch-loads user data, images,
  people and child counts for the whole page. Tests for list endpoints assert
  the query count.
- **Streaming:** files and segments are streamed (range requests included),
  never loaded fully into memory.
- **Scanner:** bounded parallelism (semaphore) for walking and probing;
  incremental by mtime/size; batched writes in transactions. Native in-process
  probing removes Jellyfin's one-process-per-file ffprobe cost.
- **Caches:** disk cache for processed images keyed by image tag; in-memory
  cache (moka) only for hot read-mostly data (users, libraries, config) with
  explicit invalidation.
- **Measure before optimising:** criterion benchmarks for naming, probing, the
  query builder and a synthetic-library scan. No micro-optimisation
  without a benchmark showing the need.

### 3.4 Compatibility guardrails
- Each router declares its routes in one table. A test checks every
  registered (method, path) exists in the spec, and `xtask api-coverage`
  regenerates `docs/api-coverage.md` (implemented vs spec operations; never
  hand-edited).
- Internal changes are free. Anything a client could observe (JSON, status
  codes, headers, IDs, image tags, playlist format) must match Jellyfin in
  shape; values Jellyfin gets plainly wrong when parsing user data may be
  corrected (ADR 0012).
- Extensions follow ADR 0005: negotiated upgrades or new routes under
  `/foxden/`, never a changed shape on an existing route.
- Plain HTTP only (HTTP/1.1, cleartext HTTP/2); internet access goes through
  a reverse proxy (ADR 0006). Jellyfin's HTTPS settings round-trip but do
  nothing.
