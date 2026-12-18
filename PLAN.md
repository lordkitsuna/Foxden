# PLAN: Jellyfin rewrite in Rust

Read only the section you need: `rg -n '^#' PLAN.md`, then `sed -n 'A,Bp' PLAN.md`.

## 1. Goal and fixed decisions

Rewrite the Jellyfin server (C#) and jellyfin-web (JS/TS) as one Rust project.
These decisions are final; do not re-open them.

- **Reference version:** Jellyfin **v10.11.11** (server and web). Sources are in
  `reference/server` and `reference/web` (gitignored, read-only). Never edit them.
- **API:** wire-compatible with Jellyfin 10.11 so the official clients (Android,
  iOS, Android TV, Kodi, Infuse, Findroid...) work. The contract is
  `spec/jellyfin-openapi-10.11.11.json`. Paths, query names, JSON field names
  (PascalCase), enum strings and status codes must match it.
- **HTTP server:** **axum 0.8** + **tower-http** (CORS, compression, tracing,
  timeouts, `ServeDir`/`ServeFile` with range requests) on tokio. Route handlers
  stay thin: extract → call a service in a framework-free crate → serialize. No
  business logic in `foxden-api`. Shared state is one `AppState` (Arc) holding the
  `PgPool` and services. axum 0.8 path syntax is `/{id}` and `/{*rest}`, never
  `/:id`. Jellyfin routes are case-insensitive (clients send
  `/Users/...` and `/users/...`): match literal segments case-insensitively
  without lowercasing parameter values such as genre or artist names (the
  mechanism is decided in P4.1; never duplicate routes per casing).
- **Database:** PostgreSQL **19** (the current stable major; GA 2026-11-19)
  via **sqlx** (tokio, rustls). Features may rely on 19; no ICU-specific
  collations (dev builds may lack ICU). Our own clean schema,
  managed by `sqlx migrate` (files in `crates/foxden-db/migrations`). Use the
  `query!`/`query_as!` macros with offline data (`.sqlx/` committed, refreshed by
  `cargo sqlx prepare --workspace`). A one-time importer from Jellyfin's
  `jellyfin.db` (SQLite) comes late (Phase 18).
- **Item IDs:** the same scheme as Jellyfin (MD5 over type name + path, see
  `LibraryManager.GetNewItemId`), so the importer and clients see stable IDs.
- **Media:** everything behind a `MediaBackend` trait in `foxden-media`. For each
  job the server tries backends in order and uses the first that can do it:
  1. **Native Rust:** probing, remux/HLS packaging (fMP4 and TS), subtitle
     extraction/conversion, images, audio decode/encode (Phase 17 crates).
  2. **GPU pipeline (Phase 16):** Vulkan Video decode → libplacebo (scale,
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
    with a small parser for the user's Sonarr/Radarr formats. One video file
    per item: no multiple versions, multi-part stacks, stub files or 3D
    filename tags; versions are dropped from the API too (ADR 0017).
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
- **First usable release (MVP) scope:** movies, TV and music libraries: scan,
  metadata, browse, direct play, remux, transcode fallback, users, web client.
  Later: SyncPlay, plugins as separate processes
  (ADR 0061: .NET plugins can't run, none run in-process), LDAP/OIDC/SSO
  sign-in. Not planned: DLNA (dropped upstream too), books and photos
  (ADR 0068).
- **License:** GPL-3.0-only (derived from Jellyfin; matches the server's
  declared `GPL-3.0-only` package licence and jellyfin-web's
  `GPL-2.0-or-later`; ADR 0002). `deny.toml` allows only GPL-3.0-compatible
  licences: MIT, BSD-2/3, ISC, Zlib, Unicode-3.0, Unicode-DFS-2016, MPL-2.0,
  CC0, BSL-1.0, Apache-2.0 (incl. `WITH LLVM-exception`), GPL-3.0, LGPL-2.1+/
  LGPL-3.0, and dual licences where one option qualifies. Not allowed:
  GPL-2.0-only, AGPL, SSPL, BUSL and other non-free or GPLv3-incompatible
  licences.
- **Rust:** stable, edition 2024, `cargo clippy -- -D warnings`, `cargo fmt`,
  `cargo nextest run`. Errors: `thiserror` in libraries, `anyhow` only in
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
               comparison for the conformance harness (Phase 17, ADR 0040)
  foxden-gpu/      Vulkan Video decode/encode + libplacebo stage (created in Phase 16)
  foxden-placebo-sys/ libplacebo FFI bindings (created in Phase 16)
  foxden-providers/ metadata refresh pipeline, MetadataProvider trait, editor
               overrides; local providers only, ADR 0060 (NFO reading itself
               lives in foxden-library::metadata)
  foxden-auth/     users, passwords, tokens, auth header, sessions
  foxden-api/      axum routers (thin), extractors (auth), error mapping
  foxden-server/   the binary: wiring, startup, scheduled tasks, WebSocket
  foxden-web/      Leptos islands web client (SSR + WASM islands)
xtask/         codegen (spec → foxden-model), helper commands
spec/          OpenAPI spec (committed)
docs/          porting notes: wire-format.md, decisions, per-phase notes
reference/     C# and web sources (gitignored)
```

## 3. Architecture and quality rules

These apply to every sub-step. A port reproduces Jellyfin's *behaviour* (what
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
- `xtask check-layers` (P1.1) enforces this table with `cargo metadata`; run it
  before every commit once it exists.

### 3.2 Design rules
- **No class hierarchies:** C# inheritance becomes enums + composition, e.g.
  `BaseItem` (2.7K lines) → `Item { common: ItemCommon, kind: ItemKind }`.
- **Split god classes by responsibility** into small modules:
  `LibraryManager` (3.4K), `BaseItemRepository` (2.7K), `DtoService` (1.5K),
  `EncodingHelper` (8.1K). The port spec lists behaviours; the main agent
  decides the Rust shape.
- **No DI container:** services are plain structs built explicitly in
  `foxden-server` and shared through one `Arc<AppState>`. Traits only where there
  are two or more implementations or an IO test seam (`MediaBackend`,
  `MetadataProvider`, `ImageProcessor`), not "one interface per class".
- **Small units:** source files ≤ ~400 lines, functions ≤ ~60 lines. Split into
  modules instead. This also keeps every read and edit cheap for the agent.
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
  the conformance harness (Phase 17): official test vectors where they exist,
  otherwise comparison against jellyfin-ffmpeg output (PSNR/SNR floor), plus
  an encoder round-trip quality floor. Until then the job falls through to the
  next backend.
- **Unsafe:** `unsafe_code = "deny"` workspace-wide. Only FFI crates may allow
  it locally, each with an ADR: `foxden-placebo-sys` (libplacebo, LGPL-2.1+, linked
  as a system library) and the Vulkan Video module in `foxden-gpu`.
- **Decisions are recorded:** every deliberate change from Jellyfin's design
  gets a short ADR in `docs/decisions/NNNN-title.md` (context, decision,
  consequence; ≤ 200 words) so later sessions don't re-argue it.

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
  query builder and a synthetic-library scan (Phase 7). No micro-optimisation
  without a benchmark showing the need.

### 3.4 Compatibility guardrails
- Each router declares its routes in one table. A test (P4.1) checks every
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

## 4. How work is split (rules for writing sub-steps)

- One sub-step = one session = one commit.
- Size limits per sub-step: port **≤ ~600 lines of C#** (non-test), or
  **≤ ~8 endpoints** whose models already exist, producing **≤ ~500 lines of
  new Rust** plus tests. If a sub-step compacts more than twice, split the next one.
- Porting pattern: helpers read the C# and return a *port spec* (public
  signatures, behaviour, constants and regexes verbatim, edge cases, test cases
  verbatim). The main agent writes Rust from the spec, never reading large C#
  files itself.
- Port the matching C# unit tests (in `reference/server/tests`) with the code.
  The Rust test name keeps the C# test name in snake_case.
- Endpoint sub-steps add an integration test per endpoint (build the router,
  call it with `tower::ServiceExt::oneshot`) that checks status and JSON shape
  against `foxden-model`.
- Tests (unit and `tests/*.rs`) may use `unwrap()`/`expect()`; `clippy.toml`
  allows both in test code. Prefer `expect("what")` where the failure would
  otherwise be unclear.
- Facts about third-party crate APIs come from the crate's source on disk:
  `scripts/crate-info <crate>@<version> --src` prints the local registry path,
  then `rg -n` in it. Never from memory, docs.rs or blog pages. Helpers never
  run `cargo` (no build, doc, fetch, test); only the main agent does.
- Order inside each phase is fixed below; IDs are `P<phase>.<n>`. A sub-step
  may be split into `a`/`b` when it is too big; record that in PROGRESS.md.

## 5. Phases

### Phase 0: Bootstrap
- P0.1 Toolchain check and workspace skeleton: all crates as empty libs/bins,
  `[workspace.dependencies]`, `[workspace.lints]` + `clippy.toml`, `deny.toml`,
  `rustfmt.toml`, `.gitignore` check, `docs/decisions/` with ADR 0001,
  `docs/wire-format.md` (from scouting), `docs/naming-split.md`.
- P0.2 Install tools user-locally if missing: `wasm32-unknown-unknown` target,
  `trunk`, `cargo-nextest`, `sqlx-cli` (postgres, rustls), jellyfin-ffmpeg
  portable linux64 (GitHub release matching 10.11.x) into `~/tools`. Record
  versions in PROGRESS Notes. A `foxden-web` hello-world built with trunk, served by
  a hello-world axum `foxden-server` (tower-http `ServeDir`).

### Phase 1: Wire model (foxden-model)
Decisions: types come from `spec/` by an `xtask gen-model` command; generated
files go to `crates/foxden-model/src/generated/` and are committed; hand-written
overrides live in `src/manual/`. serde `rename_all = "PascalCase"`; GUIDs use
Jellyfin's format (32 hex, no dashes, on output; accept both on input); enums
are strings; `Option` fields skip when null only where Jellyfin does.
- P1.1 xtask skeleton: check-layers and spec-report. (done)
- P1.2 Generate string enums. (done)
- P1.3 Wire primitives in foxden-model (`JfGuid`, `JfDateTime`) and PascalCase
  enum variants. foxden-model may not depend on foxden-core, so wire helpers live in
  foxden-model.
- P1.4 Generate object schemas (fields, Option, Vec, maps, nested refs;
  inline property enums mapped to the matching component enum). (done)
- P1.5 oneOf (4 schemas), nullable/allOf wrappers, DefaultValue enums
  (`MediaStreamProtocol` → `http` on null/empty), manual overrides; JSON
  round-trip tests. (done)
- P1.6 Query-string helpers for foxden-api: comma/pipe-delimited lists,
  bool-as-string, case-insensitive enum lists. (done)
- P1.7 Lenient request-body reader (docs/wire-format.md, "Request bodies"):
  a serde `Deserializer` adapter over `serde_json::Value` that matches
  struct field names case-insensitively (using the `fields` list serde
  passes to `deserialize_struct`), reads numbers from strings and any token
  into strings. foxden-api's JSON extractor uses it. (done)

### Phase 2: Naming (foxden-naming), *arr layout (ADR 0003)
Pure logic, no IO. Facts and the user's formats: `docs/arr-layout.md`.
Replaces the Emby.Naming port (old split in
`docs/naming-split.md`, superseded). Facts about what Sonarr/Radarr write come
from their source (Kodi/Xbmc metadata consumers, extra-file handling) and the
user's real files, never from memory. Regexes, if any, use the `regex` crate
(the *arr formats need no lookarounds), compiled once in a `LazyLock`.
- P2.1 `ExtraType` in foxden-core (mirrors `MediaBrowser.Model.Entities.ExtraType`
  for the API). (done; the other P2.1 Emby.Naming types were removed)
- P2.2 File kinds: video/audio/subtitle/NFO/image by extension (extension
  lists taken from Jellyfin's `NamingOptions.cs` as data). (done)
- P2.3 Sidecar pairing as the *arr Kodi metadata names them: `<file>.nfo`,
  `movie.nfo`, `tvshow.nfo`, `season.nfo`; `poster`/`fanart`/`banner`/
  `clearlogo`, `seasonNN-*`, `season-specials-*`, `<file>-thumb`; external
  subtitles `<file>.<lang>[.forced|.sdh|.cc|.default].<ext>` (replaces
  `ExternalPathParser`). (done)
- P2.4 Extras: extras folders (`trailers`, `featurettes`, `behind the scenes`,
  `deleted scenes`, `interviews`, `scenes`, `samples`, `shorts`, `extras`,
  `other`, `clips`, `theme-music`, `backdrops`) → `ExtraType`; files
  `trailer.*`, `sample.*`, `theme.<audio>`. (done)
- P2.5 No-NFO fallback parser for the user's Sonarr/Radarr naming formats
  (episode file incl. multi-episode style, season and series folders,
  Specials = season 0, movie file and folder), plus `{tvdb-…}`-style ID
  tags. Tests from real file names. (done)

### Phase 3: Database and domain model (foxden-db, foxden-core)
Dev/test database: a throwaway local PostgreSQL 19 in the agent workspace
(trust auth, localhost only), reached through `DATABASE_URL`. Never hard-code
or change connection strings; tests get their own databases from
`#[sqlx::test]`.
Sources: `src/Jellyfin.Database/.../Entities` (4.5K),
`MediaBrowser.Controller/Entities` (11.9K, the item class hierarchy).
- P3.1 sqlx setup, migration runner, test harness (`#[sqlx::test]`), schema
  for users, permissions, preferences, access schedules, API keys, devices.
  (done)
- P3.2 Item schema: an `items` table with the common, frequently filtered
  columns (kind, parent, name, sort name, dates, ratings, path, runtime);
  per-family side tables for typed data (video, audio, series/episode); a
  `jsonb` column only for rarely queried provider fields. Not Jellyfin's single
  wide `BaseItems` table (ADR). Ancestor closure table, item values (genres,
  studios, artists, tags), people + item-people links, search `tsvector`.
  (done; ADR 0004)
- P3.3 Media streams, chapters, attachments, images, trickplay info, media
  segments, keyframes, user data (played/position/favourite/rating). (done)
- P3.4 Rust item model in foxden-core: `ItemKind` enum and per-kind data, mapping to
  rows. Repositories for get/save/delete and the ancestor relation. (done)
- P3.5 Item query builder: the `InternalItemsQuery` subset needed by the
  Items/UserLibrary endpoints (filters, sort, paging, recursion, user data
  joins), as dynamic SQL with `sqlx::QueryBuilder`. (done)
- P3.6 Design review (user-approved): Jellyfin-exact search on a
  `clean_name` key with trigram indexes and relevance order; no copied
  series/season names; permissions as typed columns. (done)

### Phase 4: Server skeleton, auth, startup (foxden-server, foxden-api, foxden-auth)
- P4.1 axum app + tower-http layers, config (server config XML replaced by TOML in data dir),
  paths, logging, error → Jellyfin-style problem JSON, CORS, base URL,
  case-insensitive route matching, web client under `/web/` as Jellyfin does
  (`/` redirects to `web/`; SPA fallback to `index.html` only inside `/web/`;
  any other unknown path is a 404, never the SPA page),
  route tables + the spec-membership test and
  `xtask api-coverage` (section 3.4), task supervisor + graceful shutdown,
  opt-in Unix domain socket listener (Jellyfin's `kestrel:socket`
  settings) beside TCP, for reverse proxies on the same host; cleartext
  HTTP/2 on both.
- P4.2 Forwarded headers (`KnownProxies`, always trusted on the Unix
  socket; ADR 0006) → the client address used by auth and network checks.
  Auth header parsing (`Authorization: MediaBrowser ...`, `X-Emby-*`,
  `api_key` query), request guards for user/admin/elevated, policy checks
  (`Jellyfin.Api/Auth`, 0.6K). Sub-steps a–f; f (from the database audit,
  2026-11-19): token → device + user in one query, configurable pool size
  and acquire timeout, list pages (ids, items, count) in one read-only
  snapshot.
- P4.3 System/Branding/Localization/public info endpoints, `/System/Ping`.
- P4.4 Startup wizard endpoints (`StartupController`).
- P4.5 Users: AuthenticateByName, Users CRUD, password hashing (Jellyfin's
  PBKDF2 hashes verify; new ones are Argon2id since P4.7), policies,
  configuration.
- P4.6 Sessions and devices basics, API keys, QuickConnect.
- **Milestone M1:** an official client and Jellyfin's own web client log in.
  (Client test tabled: the workspace is not reachable from outside.)
- P4.7 Hardening from the M1 review (`docs/reviews/m1-jellyfin-way-review.md`,
  user-approved A–H and J): loopback proxy trust, admin-only restart, login
  throttling and no admin auto-lockout, hashed device tokens, Argon2id,
  current password for self-change, QuickConnect disabled check, login
  timing, clearer error statuses.

### Phase 5: Native probe (foxden-probe)
Fixtures: small clips generated with jellyfin-ffmpeg into `testdata/` (only
tiny files, under 200 KB each), plus `ffprobe -show_streams -show_format -of
json` output stored next to each as the oracle.
- P5.1 Container sniffing + MP4 (own box reader, ADR 0009): format, duration,
  streams, chapters.
- P5.2 Matroska/WebM (own EBML reader, ADR 0009): tracks, chapters,
  attachments, tags (cues not needed: no seeking).
- P5.3 Other containers (ADR 0009: native readers, not symphonia; TS/M2TS and
  ASF fall back to ffprobe until P5.4 makes TS feasible):
  - P5.3a WAV/RF64 and FLAC (with shared metadata, chapter and picture
    helpers).
  - P5.3b MP3 (ID3v1/v2, Xing/VBRI/LAME), and ID3v2 in front of FLAC.
  - P5.3c Ogg (Vorbis, Opus, FLAC).
  - P5.3d AVI: decided against a native reader; AVI uses the ffprobe
    fallback (ADR 0009).
- P5.4 Bitstream headers: only the fields `ProbeResultNormalizer` reads
  (profile, level, pix_fmt, bit depths, refs, sample/display aspect ratio,
  field order, colour range/space/transfer/primaries, is_avc,
  nal_length_size, Dolby Vision and display-matrix side data,
  channel_layout, bits_per_sample). Decoder heuristics that Jellyfin
  ignores (has_b_frames, chroma_location, coded size, sample_fmt) are not
  reproduced.
  - P5.4a H.264: SPS/VUI from avcC, container colour and aspect boxes
    (MP4 `colr`/`pasp`, Matroska `Colour`/display size), field order from
    the first access unit.
  - P5.4b HEVC (VPS/SPS/VUI from hvcC) and Dolby Vision configuration
    records (MP4 `dvcC`/`dvvC`, Matroska block addition mappings).
  - P5.4c AV1 sequence header (av1C), VP9 first-frame header, and
    picture sizes (JPEG/PNG) for attached pictures (with MP4 `covr`).
  - P5.4d MPEG-2 and MPEG-4 part 2 sequence headers (DVD and XviD
    remuxes in Matroska).
  - P5.4e Audio: AAC AudioSpecificConfig, AC-3/E-AC-3 headers (bit rate,
    channel layout, Atmos profile), channel layouts and depths for the rest.
  - P5.4f DTS (core extensions and the extension substream: DTS-ES,
    96/24, DTS-HD HRA/MA, Express, DTS:X profiles; layouts) and TrueHD/MLP
    (major sync: layout, depth, Atmos profile).
- P5.5 Map probe result → `MediaStream`/`MediaSourceInfo` exactly as
  `ProbeResultNormalizer` does (2.6K lines: split in a/b/c).
  - P5.5a Domain `MediaStream` (foxden-core) and the per-stream mapping
    (`GetMediaStream`: types, aspect ratio, anamorphic, frame rates, bit
    depth, bit rates incl. Matroska statistics tags, titles, flags).
  - P5.5b `MediaInfo`: container name, size, bit rates, runtime, common
    tags (titles, numbers, dates, album, artists, genres, copyright
    studios, iTunes EXTC rating), WTV tags, chapters, attachments, the
    subtitle filter, estimated audio bit rates, TS timestamp, 3D mode.
  - P5.5c People and audio tags: domain people (`PersonKind`) and
    provider ids; `SetAudioInfoFromTags` (composer ... remixer, performer
    regex with title-cased instruments, album artists, track/disc,
    organization/ensemble/publisher/label studios, MusicBrainz ids), WTV
    `WM/MediaCredits`, the iTunes `iTunMOVI` plist (with Jellyfin's
    last-key and people-overwrite quirks).

### Phase 6: Local metadata (foxden-library `metadata` module)
Kodi NFO reading as Sonarr/Radarr/Lidarr write it (section 1, Metadata).
Sources: `MediaBrowser.XbmcMetadata/Parsers` (read side only; the savers are
not ported). Fixtures: real *arr NFOs in `testdata/nfo/` (start with
`testdata/nfo/sonarr-episode.nfo`; ask the user for more as needed).
- P6.1 Common NFO parser: tolerant XML reading (quick-xml), `uniqueid` with
  `default`, ratings, genres, studios, tags, actors (name/role/thumb/order),
  dates, `<thumb>`/`<fanart>` URLs; ignored fields per section 1; result is a
  plain `NfoData` struct with no DB types.
- P6.2 Series/season/episode NFOs: `tvshow.nfo` (legacy `<id>`, `uniqueid`
  incl. tvmaze, `<status>`, `<enddate>`, actors in document order when there is
  no `<order>`), `season.nfo`, episode NFO by basename. Multi-episode files
  hold several `<episodedetails>` roots with no wrapper (not well-formed XML):
  read them as a sequence of root elements, never with a strict single-root
  parser. Result as in Jellyfin's `EpisodeNfoParser.cs:47-100`: one episode
  item, `IndexNumber` = first, `IndexNumberEnd` = max episode, name /
  original title / overview joined with `" / "`.
  Fixtures: `testdata/nfo/sonarr-tvshow.nfo`,
  `testdata/nfo/sonarr-multi-episode.nfo`.
- P6.3 Movie NFOs: `movie.nfo`, `<name>.nfo`, `VIDEO_TS.nfo`; collections
  (`<set>`).
- P6.4 Music: `artist.nfo`, `album.nfo`, and embedded tags (ADR 0013; titles,
  track/disc numbers, album artist, MusicBrainz IDs); tags win over NFO for
  tracks.
  - P6.4a `artist.nfo`/`album.nfo` (Jellyfin reads them with the plain
    `BaseNfoParser`: common elements only).
  - P6.4b Embedded audio tags read like ATL 7.9 (ADR 0013), in three
    parts:
    - P6.4b1 Raw tag fields from foxden-probe's readers (ID3v1, ID3v2 frames
      with their separate values, Vorbis comments, MP4 `ilst` incl.
      `----` atoms, Matroska SimpleTags with target types) and a small
      APEv2 reader.
    - P6.4b2 The ATL view: tag priority per format, field maps,
      multi-values joined with U+001F, dates (`MetadataHolder.Date`),
      track/disc numbers, additional-field keys, lyrics.
    - P6.4b3 `AudioFileProber.FetchDataFromTags`: people (album artists,
      artists, composers), artists, album artists, name, album, numbers,
      dates, genres, ReplayGain, MusicBrainz ids, lyrics, with the
      library options (non-standard ARTISTS tags, custom delimiters and
      whitelist) and ffprobe values as the fallback.
- P6.5 Local artwork discovery for every item kind (the *arr/Kodi file names,
  season posters, episode `-thumb`, embedded cover art) → image records.
- P6.6 Merge rules: NFO + filename fallback + DB overrides/locks → item fields,
  with a test table of precedence cases.

### Phase 7: Library scanning (foxden-library)
Sources: `Emby.Server.Implementations/Library` (10.2K, resolvers 2.5K),
`LibraryManager`, `MediaBrowser.Controller/Entities`.
- P7.0 Write path for scans (database audit, 2026-11-19), before the
  scanner: saving an unchanged item writes nothing (upsert only when a
  column differs; side tables and ancestors only when changed); batch save
  of many items in one transaction with set-based statements (`unnest`);
  ancestor rows updated incrementally, including a moved folder's whole
  subtree in one statement. Tests assert unchanged rescans write no rows.
- P7.1 Virtual folders (libraries) config + `LibraryStructureController`.
  - P7.1a Storage (ADR 0014): foxden-core `Library`, `CollectionType`,
    `LibraryOptions` (C# constructor defaults), migration and
    `LibraryRepository`.
  - P7.1b foxden-library service (name rules, numbering, path checks,
    PathInfos) and the 8 `/Library/VirtualFolders` endpoints.
- P7.2 File system walker, ignore rules (`.ignore`, CoreResolutionIgnoreRule).
  - P7.2a Ignore rules, pure: `IgnorePatterns` globs, `CoreResolutionIgnoreRule`,
    `.ignore` rule matching (`DotIgnoreIgnoreRule.CheckIgnoreRules`), C# tests.
  - P7.2b Walker: folder listings with metadata, nearest-`.ignore` lookup,
    bounded parallelism, symlink loops.
- P7.3 Movie resolver (+ extras folders; one video file per movie, ADR 0003);
  identity from the movie NFO when present.
- P7.4 Series/Season/Episode resolvers; season/episode numbers from NFOs first,
  `foxden-naming` only as fallback.
- P7.5 Music: artist/album/track resolvers from embedded tags first.
- P7.6 Scanner: diffing, item ID generation, saving, removing missing items,
  progress reporting, probe on new/changed media files, unmatched-items report.
  - P7.6a foxden-core item keys: sort names (`CreateSortName`, `ModifySortChunks`,
    kind overrides), user data keys and presentation keys per kind.
  - P7.6b Item building: resolved movies/series/music -> `Item`s with ids,
    links, library folder items, extras as owned items, file data, ancestors.
  - P7.6c Metadata on scan: NFOs merged (`apply_local_metadata`), probing of
    new or changed files only, embedded audio tags (`apply_audio_tags`).
    - P7.6c1 `Item` gains provider ids, genres, studios, tags, artists,
      album artists and people, with their foxden-db read and change-aware
      set-based write paths (person ids as Jellyfin's by-name ids).
    - P7.6c2 NFOs on scan: `ItemMetadata` <-> `Item`, read and merge, keys.
    - P7.6c3 Probing new or changed files only, embedded audio tags.
  - P7.6d Scan run: per library diff against stored items, batch saves,
    removals (skipping unreadable media folders), removed libraries,
    progress, unmatched-items report.
  - P7.6e Synthetic-library scan benchmark (criterion, PLAN 3.3).
- P7.7 Library monitor (notify crate) and the scan scheduled task. A changed
  sidecar (`.nfo`, image) refreshes only that item's metadata/images without
  re-probing the media file.
  - P7.7a Scan coordinator: one full scan at a time, every 12 hours and on
    request (`POST /Library/Refresh`, `refreshLibrary`), refresh state in
    `VirtualFolderInfo` (the task framework itself is P14.3).
  - P7.7b File-system monitor (notify) for libraries with the real-time
    monitor on: debounced rescans of the changed library.

### Phase 8: Browse API
- P8.1 `ItemsController` (`/Items`, `/Users/{id}/Items`) on top of P3.5,
  split:
  - P8.1a `ItemQuery`: the user's content restrictions (libraries,
    parental rating, blocked unrated kinds, blocked/allowed tags with the
    series' tags) and the plain `/Items` filters (likes, name ranges,
    minimum ratings, official ratings, overview/rating/provider presence,
    locked, genre/studio/artist/album ids, person name and kinds, date
    last saved, extras, series status, missing/unaired); tag and genre
    matching on a stored clean value.
  - P8.1b Parental ratings: `GetRatingScore` and the scanner's inherited
    rating and unrated kind, so the restrictions have data.
  - P8.1c `GET /Items`, `GET /Users/{userId}/Items`: query string, parent
    and visibility, a base `BaseItemDto`; filters on data not stored yet
    (images, streams, video type, 3D, HD/4K) are accepted and ignored.
  - P8.1d Resume items and the item user data endpoints (6).
- P8.2 `UserLibraryController`, `UserViewsController`, DTO builder
  (`DtoService`: fields, image tags, user data, child counts), split:
  - P8.2a DTO builder (`DtoService`), each lookup batched per page (a
    fixed number of queries per page); image tags once images are stored
    (Phase 9), media sources and streams with Phase 10. Split:
    - P8.2a1 Fields from the item alone: settings, overview, taglines,
      tags, genres and studios with their by-name ids, people, provider
      ids, path, sort name, parent id, dates, episode/series/audio/video
      properties, size and HD.
    - P8.2a2 Fields from related items: series and season names and ids,
      album ids, artist items, special feature and local trailer counts.
    - P8.2a3 Per user: user data (batched), recursive and child counts,
      play access, can delete/download.
  - P8.2b `GET /Items/{itemId}`, `/Items/Root`, intros, local trailers,
    special features, favourites and ratings (`UserLibraryController`
    without Latest).
  - P8.2c `GET /Items/Latest` (grouping by parent, `GroupItems`).
  - P8.2d `UserViewsController` (`/UserViews`, grouping options).
- P8.3 `TvShowsController` (NextUp, Episodes, Seasons, Upcoming), split:
  - P8.3a `/Shows/{seriesId}/Seasons` and `/Shows/{seriesId}/Episodes`
    (`Series.GetSeasons`/`GetEpisodes`: season order, specials placed by
    airs-before/after, missing episodes, `startItemId`, adjacent items).
  - P8.3b `/Shows/NextUp` and `/Shows/Upcoming` (`TVSeriesManager`).
- P8.4 Artists, Genres, MusicGenres, Studios, Persons, Years, Filters,
  split:
  - P8.4a By-name items: after each scan, an item for every genre, music
    genre, studio, person and artist name in use (Jellyfin's
    `GenresValidator`, `MusicGenresValidator`, `StudiosValidator`,
    `PeopleValidator`, `ArtistsValidator`), dead ones removed; an
    unchanged rescan still writes nothing.
  - P8.4b `/Genres`, `/MusicGenres`, `/Studios`, `/Persons` and their
    `/{name}` items (`GetItemValues`: by-name items used by visible items).
  - P8.4c `/Artists`, `/Artists/AlbumArtists`, `/Artists/{name}`.
  - P8.4d `/Years`, `/Years/{year}`.
  - P8.4e `/Items/Filters`, `/Items/Filters2`.
- P8.5 Search, Suggestions, Movies (recommendations), InstantMix, Trailers,
  split:
  - P8.5a `/Search/Hints` (`SearchEngine`, `SearchHintResult`).
  - P8.5b `/Items/Suggestions`, `/Trailers`, `/Movies/Recommendations`.
  - P8.5c InstantMix (8 endpoints, `MusicManager`).
- P8.6 `PlaystateController`, user data endpoints, `DisplayPreferences`,
  split:
  - P8.6a Played and unplayed marks (`/UserPlayedItems/{itemId}`, folders
    marking every item below).
  - P8.6b `DisplayPreferences` (stored per user, client and id).
  - P8.6c Playback reports (`/Sessions/Playing*`, `/PlayingItems/*`) as
    far as they change user data (position, played, play count); the
    session side (now playing, WebSocket) stays with P14.2.
- P8.7 Playlists and Collections, split:
  - P8.7a Storage (ADR 0016): linked children (ordered item ids per
    playlist or collection), playlist owner, shares, open access and
    media type; the playlists folder item. Ids as Jellyfin's paths give.
  - P8.7b Playlists: create, get, update, users (`PlaylistsController`
    minus items); visibility (owner, shares, open access).
  - P8.7c Playlist items: get (`PlaylistItemId`), add (folders, artists
    and genres expanded), remove, move.
  - P8.7d Collections: create (the Collections library made on first
    use), add, remove; scans keep collections.
  - P8.7e Linked children elsewhere, split:
    - P8.7e1 Visibility of playlists (sharing) and collections (a child
      in the user's libraries) in every item query; `/Items?parentId=` a
      playlist (in order) or collection (by premiere date).
    - P8.7e2 The playlists view in `/UserViews`, child counts and played
      state of playlists and collections, played marks over linked
      children.
    - P8.7e3 `collapseBoxSetItems` (`CollapseItemsWithinBoxSets`),
      collection ratings from their items.
- P8.x Query-count tests for every list endpoint (a page of 1 and of 100 run
  the same number of queries) and `EXPLAIN` review of the list, search and
  descendant queries on a real scanned library; index changes only with
  plan evidence (database audit, 2026-11-19). Split:
  - P8.x1 A query-counting test harness (`sqlx::query` tracing events) and
    count tests for the list endpoints; per-item queries found are batched
    (next up runs one query per series).
  - P8.x2 `EXPLAIN ANALYZE` of the list, search and descendant queries on
    the 5000-item benchmark library (`docs/performance.md`); indexes only
    where a plan shows the need.
- **Milestone M2:** browse movies/TV/music in an official client.

### Phase 9: Images (foxden-images)
- P9.1 Image store: serve the local artwork found in P6.5; fetch-on-first-use
  of NFO image URLs into the cache (`Metadata.FetchNfoImageUrls`).
  Embedded cover art (attached-picture streams the probe reports, as
  Jellyfin's `EmbeddedImageProvider` picks them) is extracted here too. Split:
  - P9.1a Scans store each item's local artwork (`Item::images`, the
    `item_images` table, rewritten only when changed; sizes and blurhashes
    kept while the file is unchanged).
  - P9.1b DTO image fields: `ImageTags`, `BackdropImageTags`, blurhashes,
    and the series/album/parent image tags and ids.
  - P9.1c Embedded cover art (audio attached pictures) extracted to the
    cache as the item's primary image.
  - P9.1d Scans store the images NFOs name (`ImageSource`: local paths,
    and URLs kept as the image path) for kinds without folder artwork;
    fetching a URL on first use is part of P9.3.
  - P9.1e Video embedded images (`EmbeddedImageProvider`): Matroska
    image attachments and MP4 cover art as primary, backdrop and logo.
- P9.2 Processing: decode, resize/crop, JPEG/PNG/WebP output, blurhash, cache
  keyed like Jellyfin's image tags (plus the output format). Split:
  - P9.2a Image facts on scans: foxden-images reads sizes and blurhashes
    (Jellyfin's component counts, 128 px sample), scans fill them for
    local images lacking them (failures stored as an empty blurhash, not
    retried while the file is unchanged); `PrimaryImageAspectRatio`.
  - P9.2b Processing and the processed-image cache (`ProcessImage`,
    `EncodeImage`): b1 sizes (`DrawingUtils`), output format choice,
    JPEG/PNG/WebP encoding, the cache and the keep-the-original rules;
    b2 overlays (blur, background colour, foreground layer, played
    percentage and unplayed count indicators).
- P9.2c JPEG XL output (ADR 0008), optional at build time: features
  `jxl-libjxl` (default; libjxl via `jpegxl-rs`, vendored) or `jxl-rust`
  (pure-Rust `jxl-encoder`, AGPL-3.0; About page shows licence + source
  link), or neither; both = compile error; one `JxlEncoder` trait in
  foxden-images with an implementation per feature. Lossless recompression of
  JPEG artwork served at its own size (verify each backend's JPEG-transcode
  support and that it is reversible; a backend without it encodes from
  pixels), high-quality VarDCT/Modular otherwise; sent only when asked
  (`Accept: image/jxl` without an explicit `format`, or our web client's
  `<picture>`). Never rewrite users' files. CI builds all three variants
  (`scripts/check-jxl-variants`); `deny.toml` allows AGPL-3.0 for
  `jxl-encoder` and its two AGPL dependencies only.
- P9.3 `ImageController` part 1 (item images, GET/HEAD with all size params).
  A stored image whose file is gone (a cleared cache) answers as Jellyfin
  does; extracted covers come back on the track's next probe. Split:
  - P9.3a `GET /Items/{itemId}/Images` and the three GET/HEAD item image
    routes for local files: parameters, format from `format` or `Accept`
    (JPEG XL per ADR 0008), processing off the async threads with a limit,
    Jellyfin's response headers.
  - P9.3b NFO image URLs fetched into the cache on first request
    (`ConvertImageToLocal`: each `|`-separated URL in turn; when all
    answer 404/403 the image row is removed so it is not retried until the
    NFO changes), sizes and blurhash stored; outbound HTTPS with reqwest on
    rustls (ring, as sqlx).
- P9.4 `ImageController` part 2 (user, person, genre... images; upload/delete).
  Split:
  - P9.4a User images: `GET`/`HEAD`/`POST`/`DELETE /UserImage` and the
    hidden `/Users/{userId}/Images/...` forms; base64 uploads stored as
    `<config>/users/<name>/profile.<ext>`; `UserDto.PrimaryImageTag`.
  - P9.4b By-name images: b1 the routes (`/Artists`, `/Genres`,
    `/MusicGenres`, `/Persons`, `/Studios` `{name}/Images/...`); b2
    people's photos from NFO actor `<thumb>` URLs (stored with the
    credits, set as the person's primary image when it has none, as
    `UpdatePeople` does; fetched on first request).
  - P9.4c Item image upload, delete and reindex (`POST`/`DELETE
    /Items/{itemId}/Images/...`), ADR 0018: c1 uploads (source
    `Uploaded`, kept by scans and winning over other sources of their
    kind) and deleting uploads; c2 hidden images (deleting folder, NFO or
    embedded images hides them from scans, files untouched) and
    reindexing.
  - P9.4d Splashscreen (`/Branding/Splashscreen`).

### Phase 10: Playback I: decisions and direct play (foxden-media)
Sources: `MediaBrowser.Model/Dlna` (5.1K: StreamBuilder, profiles, conditions).
- P10.1 Device profile model + condition evaluator.
- P10.2 `StreamBuilder` port: a) the decision model (`MediaSource`,
  `MediaOptions`, `StreamInfo` state, `TranscodeReasons`, video range),
  shared helpers and the audio decision; b) subtitles (subtitle profile
  choice, default subtitle stream; before video, which uses them); c) the
  video decision; d)
  Jellyfin's `StreamBuilderTests` fixtures run through foxden-api's DTO
  conversion (`DeviceProfile` and `MediaSourceInfo` into foxden-media).
  `StreamInfo.ToUrl` comes with P10.3.
- P10.3 `MediaInfoController` and media sources; one media source per
  item (ADR 0017):
  - a) the scanner stores probed streams, chapters and attachments
    (`media_streams`, `chapters`, `attachments`), read back by foxden-db.
  - b1) media sources in foxden-media: `MediaSource` from an item and its
    streams (`GetVersionInfo`), `MediaStreamSelector` and
    `MediaSourceManager`'s default tracks from the user's preferences and
    remembered choices, playback permissions; `HasSubtitles` and the
    MPEG-TS timestamp stored per file.
  - b2) the `MediaSourceInfo`, `MediaStream` (display titles, localized
    labels, video range) and `ChapterInfo` DTOs, and the `MediaSources`,
    `MediaStreams` and `Chapters` item DTO fields, loaded per page.
  - c) `StreamInfo.ToUrl` and `GetSubtitleProfiles` (stream and subtitle
    URLs), with the StreamBuilder fixtures' URL checks.
  - d) `PlaybackInfo` (GET and POST, `MediaInfoHelper`), `LiveStreams`
    open/close (files only), `Playback/BitrateTest`.
  - e) the version endpoints of `VideosController` as ADR 0017 answers
    them (`MergeVersions` refused, `AlternateSources` delete a no-op,
    `AdditionalParts` empty).
- P10.4 Static streaming: `/Videos/{id}/stream`, `/Audio/{id}/stream`, range
  requests, `UniversalAudio`, downloads:
  - a) `MimeTypes` (MediaBrowser.Model/Net) in foxden-core, and the
    progressive stream request: `StreamingRequestDto`/`VideoRequestDto`
    parameters (with the legacy `Params`), the static part of
    `StreamingHelpers.GetStreamingState` (item, media source by id,
    output container, content type).
  - b) ASP.NET's `PhysicalFileResult` with range processing as a foxden-api
    file responder (single ranges, 416, `If-Range`, conditional
    requests, `Last-Modified`, HEAD) and the four stream routes, static
    only (a non-static request fails until Phase 12 transcodes).
  - c) `/Audio/{itemId}/universal` and `/Items/{itemId}/Download`,
    `/Items/{itemId}/File`.
- P10.5 Server-side stereo downmix preference (ADR 0011): per-user and
  per-device setting (off by default) stored in the database, read and
  written through `/foxden/`; when on, the playback decision caps the device's
  audio channels at 2 so multichannel audio is mixed by the server, while
  video keeps its direct-play or remux decision.
- P10.6 Smarter decisions (ADR 0019), layered on the faithful port: a
  compatible same-language audio track as the default, audio-only work
  when the video fits, peak bitrate (measured at scan time) for bitrate
  limits, decision reasons recorded, per-device overrides, and the safe
  retry (failed bolder decisions remembered per device, the retry gets
  the conservative decision). DTS core copy, Dolby Vision 7 to 8.1 and
  scan-time keyframes land with the remuxer in Phase 11 (P11.1, P11.2).
  Each layer is switchable (`extensions.toml`) and tested against the
  faithful decision and in its failure path:
  - a) decision records: every PlaybackInfo and universal audio decision
    stored per play session (user, device, item, source, method,
    reasons, the layers that changed it), pruned by age; an admin
    `/foxden/` route lists them for the dashboard.
  - b) the compatible audio track: with no track chosen by the client,
    a same-language track the device plays directly becomes the default
    instead of transcoding the default one; marked as a bolder layer.
  - c) the safe retry: bolder decisions remembered per device and media
    characteristics; a failure (PlaybackInfo again for the item with
    direct play or direct stream off, a stop report with `Failed`, or a
    stop within seconds of the start) marks it, the retry and later
    files like it get the faithful decision; `/foxden/` routes to list and
    reset what a device learned.
  - d) audio-only work: where the faithful decision transcodes video
    only because of the audio, keep the video copyable.
  - e) peak bitrate: the probe measures the highest bitrate over a few
    seconds at scan time (stored per file); bitrate limits use it
    instead of the container average (a bolder or stricter layer by
    case):
    - e1) foxden-probe: the peak bitrate over a sliding window, from MP4
      sample tables (sizes and decode times) and Matroska cluster sizes
      and timestamps (cluster bodies skipped), in `ProbeResult`;
    - e2) stored per file (migration, a re-probe of files lacking it)
      and the decision layer.
  - f) per-device overrides set by an administrator (relax or tighten
    what a device's profile claims), with `/foxden/` routes.
- **Milestone M3:** direct play works in official clients and Jellyfin web.

### Phase 11: Playback II: native remux and subtitles
- P11.1 Keyframe extraction (port `Jellyfin.MediaEncoding.Keyframes`) and
  segment planning (`Jellyfin.MediaEncoding.Hls`). Keyframes recorded at
  scan time (ADR 0019). Split:
  - P11.1a foxden-probe reads each video file's keyframe times: Matroska Cues
    of the first video track (Jellyfin's extractor), else the keyframe
    flags of that track's blocks; MP4 `stss` with presentation times
    through `ctts` and the edit list (what ffprobe's packet flags give).
  - P11.1b Stored per item at scan time (table `item_keyframes`, files
    probe again), loaded for playlists.
  - P11.1c Segment planning and the main playlist text (foxden-media
    `hls_playlist`, Jellyfin's `DynamicHlsPlaylistGenerator` and its tests):
    keyframe segments whenever stored keyframes exist and video is copied.
- P11.7 DTS core copy in the remux path (ADR 0019, 2).
- P11.8 Dolby Vision profile 7 to 8.1 while remuxing (ADR 0019, 5).
- P11.2 fMP4 segment writer (init + media segments) from MKV/MP4 packets.
  Demuxing lives in foxden-probe next to the container readers it shares;
  the writers live in foxden-media. Split:
  - P11.2a Matroska packet reader (foxden-probe `MatroskaDemuxer`): blocks and
    groups, lacing, header stripping and zlib, seeking by Cues or cluster
    timestamps; checked against ffprobe's packets.
  - P11.2b MP4 packet reader (`Mp4Demuxer`): sample tables to packets with
    decode and presentation times, seeking to a sync sample.
  - P11.2c fMP4 sample entries from codec private data and decode times
    for Matroska video (PTS only in the file), checked against ffmpeg's
    mov muxer. Split:
    - P11.2c1 Video: avc1, hvc1 (array completeness), av01, vp09 (vpcC
      as ffmpeg derives it), `fiel`, `colr`, `pasp`, Dolby Vision
      `dvcC`/`dvvC`; decode times from presentation times.
    - P11.2c2 Audio: mp4a/esds (AAC, MP3), ac-3/dac3 and ec-3/dec3 from
      frame headers, Opus/dOps, fLaC/dfLa, alac.
  - P11.2d fMP4 writer: init segment and media segments (`moof`/`mdat`),
    checked by reading the output back with ffprobe.
  - P11.2e Segment cutting by `SegmentPlan`: segment n from its keyframe,
    source timestamps kept (Jellyfin's `-copyts`).
- P11.3 MPEG-TS segment writer.
- P11.4 `DynamicHlsController` remux path: master/main playlists, segment
  endpoints, `HlsSegmentController`, job tracking. Split:
  - P11.4a The encoding request (`BaseEncodingJobOptions`,
    `StreamingRequestDto`, `VideoRequestDto`, stream options, legacy
    `Params`) and the encoding job state the remux path needs
    (`AttachMediaSourceInfo` stream choice, requested profiles, levels,
    range types and limits, `CanStreamCopyVideo`/`CanStreamCopyAudio`,
    `TryStreamCopy`, output bitrates and channels) in foxden-media.
  - P11.4b HLS codec strings (`HlsCodecStringHelpers`) and the master
    playlist (`DynamicHlsHelper`) for remuxes; `/Videos/{itemId}/master.m3u8`
    GET and HEAD.
  - P11.4c `main.m3u8` (stored keyframes) and the segment endpoints with
    the init segment, served by `RemuxSource` through a per-session job
    registry (probe and plan kept between segment requests).
  - P11.4d `HlsSegmentController` routes, `live.m3u8`, and the audio HLS
    routes for audio remuxes.
- P11.5 Subtitles: extraction (text and PGS), SRT/ASS/VTT conversion,
  `SubtitleController`, external subtitle files. ADR 0021: text tracks
  extracted natively during the scan's probe (Matroska blocks on the
  peak-bitrate cluster walk, MP4 text samples), image tracks and stale
  caches extracted in the background as soon as `PlaybackInfo` answers,
  so subtitle requests answer from the cache. Split:
  - P11.5a1 The subtitle track model (`SubtitleTrackInfo`), Jellyfin's
    writers (SRT, WebVTT, ASS, SSA, TTML, JSON), `FilterEvents`, the
    parser dispatch by extension and the SubRip loader of libse 4.0.12
    (the SubtitleEdit library Jellyfin parses with), in foxden-media.
  - P11.5a2 The libse loaders for ASS, SSA and WebVTT (character set
    detection moved to P11.5c).
  - P11.5b Native extraction into the subtitle cache, byte for byte as
    ffmpeg's `-c:s copy`/`-c:s srt` would write it (Matroska SubRip,
    ASS/SSA and WebVTT tracks, MP4 `tx3g`), during the scan's probe, with
    the file's size and time recorded so stale entries are redone. Split:
    - P11.5b1 The copies: ffmpeg's SRT and ASS muxers over demuxed
      packets (SubRip, ASS/SSA), the start time shift of ffmpeg without
      `-copyts`, `SetAssFont`, the cache paths; oracles from
      jellyfin-ffmpeg.
    - P11.5b2 The `-c:s srt` conversions: ffmpeg's text, `mov_text` and
      WebVTT decoders to ASS events and its SRT encoder.
    - P11.5b3 Extraction during the scan's probe (Matroska text blocks on
      the cluster walk, MP4 text samples) and the cache records (file size
      and time) that mark stale entries.
  - P11.5c `SubtitleController` stream routes (`Stream.{format}`, with a
    start position, `subtitles.m3u8`), sidecar files and `.mks`, PGS as a
    raw stream. Split (scans did not yet find sidecar subtitles):
    - P11.5c1 The stream routes and `subtitles.m3u8` for embedded text
      tracks: the cache (extracted on demand when missing or stale, one
      extraction per source at a time), `ConvertSubtitles` (parse,
      `FilterEvents`, writer), the VTT time map.
    - P11.5c2 Sidecar subtitles on scans. Jellyfin 10.11 numbers external
      streams first (subtitles, then audio, from 0) and the file's own
      streams after them, mapping back to file positions with
      `EncodingHelper.FindIndex` (position among streams with the same
      `Path`). Split:
      - P11.5c2a `ExternalPathParser` (language, title, default, forced and
        hearing-impaired flags from the name) and `GetExternalFiles` (files
        in the video's folder and its internal metadata folder whose name
        starts with the video's plus a flag delimiter), with Jellyfin's
        tests.
      - P11.5c2b Split:
        - P11.5c2b1 Sidecars probed natively as ffprobe reads them
          (foxden-probe), and `FindIndex` where a stream index was taken as a
          file position (remux, subtitle cache).
        - P11.5c2b2 The scan: the folders listed, sidecars probed and
          numbered, the sidecar set recorded on the item so rescans
          notice changes (and an unchanged one writes nothing).
        The whole: listing the two folders per scan (each sorted), sidecars
        probed natively into external streams (codec
        from the extension as ffprobe names it, `.mks` through the
        Matroska probe), Jellyfin's numbering, `FindIndex` wherever a
        stream index meant a file position (remux, subtitle cache), and
        rescans: a changed sidecar set refreshes the item's streams
        (`ProbeProvider.HasChanged`), an unchanged one writes nothing.
    - P11.5c3 Serving sidecars: character sets, `.mks` through the cache,
      PGS (`.sup`) as a raw stream, formats only ffmpeg reads.
    Character sets of sidecar files: Jellyfin runs
    `CharsetDetector.DetectFromStreamAsync` (UTF.Unknown 2.6, a port of
    Mozilla's universalchardet) on every external text subtitle and
    re-encodes it to UTF-8 when an encoding is detected (else the bytes
    are read as UTF-8); `GetSubtitleFileCharacterSet` passes the name to
    ffmpeg as `-sub_charenc`. Decided in ADR 0022: `chardetng` with `encoding_rs`.
  - P11.5d Background extraction when `PlaybackInfo` answers (image
    tracks: PGS natively), subtitle requests waiting for it.
  - P11.5e The other `SubtitleController` routes: delete, upload, fallback
    fonts, remote search with no providers. Split:
    - P11.5e1 Fallback fonts (`EncodingOptions.FallbackFontPath`) and the
      remote subtitle routes with no provider installed.
    - P11.5e2 Upload and delete. Media folders stay read-only (PLAN
      section 1, as ADR 0018 does for images): uploads go to the item's
      internal metadata folder whatever `SaveSubtitlesWithMedia` says,
      deleting an upload deletes its file, deleting a media-folder sidecar
      hides it from later scans; the item's streams are refreshed at once
      (the scan's probe for one item).
- P11.6 Moved to Phase 12 as P12.3b (it needs the ffmpeg runner and the
  argument builder of P12.2 and P12.3).

### Phase 12: Playback III: backend chain + ffmpeg fallback (software only)
Sources: `TranscodeManager`, `EncodingJobInfo`, and from `EncodingHelper.cs`
(8.1K lines) **only** the software paths listed. No hardware branches: those
are replaced by the GPU pipeline (Phase 16).
- P12.1 Backend chain in `foxden-media`: `MediaBackend::can_handle(job) ->
  Accept | Decline(reason)`, ordered selection, `FallbackPolicy`
  (`Ffmpeg` default, `Fail` opt-in), PlaybackInfo error reporting, startup
  check for the ffmpeg binary + dashboard warning. Split:
  - P12.1a The chain: `MediaBackend` (native remux, ffmpeg), ordered
    selection with each decline's reason logged, `FallbackPolicy` in
    `transcoding.toml`, and the stream and HLS routes choosing through it
    (an ffmpeg choice still answers 500 until P12.2 runs it).
  - P12.1b The ffmpeg binary found and validated at startup as Jellyfin
    does (`--ffmpeg`/`JELLYFIN_FFMPEG`, `EncoderAppPath`, `$PATH`), the
    warning when missing (logged and kept for the dashboard), and
    PlaybackInfo marking sources no backend can serve as not
    transcodable.
- P12.2 ffmpeg process runner: spawn, progress parsing, kill on stop/timeout,
  throttling, segment cleanup, transcode dir. Split:
  - P12.2a `TranscodeManager` core: spawn with a per-job log, progress
    from stderr (`JobLogger`), the job registry (play session, device,
    path; active requests), ping and kill timers, kill with file
    deletion, the transcode folder (`TranscodingTempPath`, emptied at
    startup).
  - P12.2b `TranscodingThrottler` (pause/resume on stdin) and
    `TranscodingSegmentCleaner`, with their `EncodingOptions` settings.
- P12.3 Software argument builder: H.264 (libx264) + AAC, HLS output, audio-only
  transcodes. Stereo downmix filters for all five `DownMixStereoAlgorithm`
  values plus `DownMixAudioBoost`, as `EncodingHelper` builds them, with
  Dave750 as our default (ADR 0011).
  - P12.3a1 Audio arguments: encoder choice, bit rate and VBR, channels,
    sample rate, the downmix filters and boost (`GetAudioFilterParam`,
    `DownMixAlgorithmsHelper`), the HLS audio arguments
    (`DynamicHlsController.GetAudioArguments`) and the progressive ones
    (`GetProgressiveVideoAudioArguments`, the audio part of
    `GetProgressiveAudioFullCommandLine`).
  - P12.3a2 Video arguments: libx264 (`GetVideoEncoder`,
    `GetVideoQualityParam`: preset, CRF or bit rate, profile, level), HLS
    keyframe arguments, the software filter chain (scale, pixel format,
    deinterlace, frame rate).
  - P12.3a3 Inputs and whole command lines: `GetInputArgument`, input
    modifiers and seeking, `-map`, threads; HLS fMP4 and MPEG-TS
    (`DynamicHlsController.GetCommandLineArguments`) and progressive video
    and audio command lines, run through jellyfin-ffmpeg on the fixtures.
  - P12.3a4 HLS through ffmpeg: the master, variant and segment routes
    start, seek and restart jobs, wait for segments, count requests and
    record download positions.
    - P12.3a4a `encoding.toml` read with Jellyfin's defaults for missing
      keys (transcode and pacing settings); video and audio HLS through
      ffmpeg: master and variant for ffmpeg choices, `GetDynamicSegment`
      (output path, start, seek restart, wait, serve, request counts,
      download positions).
    - P12.3a4b `live.m3u8` (an ffmpeg event playlist) and the legacy
      `HlsSegmentController` file routes over the transcode folder.
  - P12.3a5 Progressive streams through ffmpeg (a growing output file read
    as it is written, bytes downloaded recorded).
    - P12.3a5a The video and audio stream routes when not static
      (`GetTranscodedFile`, `ProgressiveFileStream`).
    - P12.3a5b `/Audio/{itemId}/universal` when it transcodes: the HLS
      master playlist and the progressive stream it builds.
  - P12.3a7 Encoder presets that adapt to the host (ADR 0025): read
    ffmpeg's `speed=`, learn per host the speed of each (resolution,
    codecs, preset) under load, start software encodes at the slowest
    preset that keeps a safe margin; optionally step presets up or down
    at segment boundaries during playback (restarting as a seek does),
    with hysteresis and total-load checks; an admin's `EncoderPreset`
    wins; settings in `transcoding.toml`, every choice logged.
    - P12.3a7a Speed reading (`speed=`), the per-host speed store (learned
      from every software x264/x265 encode), and the starting preset
      chosen from it behind `AdaptiveEncoderPreset` (ladder from
      Jellyfin's default to medium with Jellyfin's x264 options kept).
    - P12.3a7b Preset changes during playback at segment boundaries
      (restart as a seek does, hysteresis, total-load checks).
- P12.3b (was P11.6) Audio-only transcode path for audio-codec mismatch
  (video copied; audio through the backend chain, i.e. ffmpeg until Phase
  17 makes it native).
  - P12.3b1 Video copied, audio transcoded, end to end through ffmpeg
    (HLS MPEG-TS and fMP4, progressive): the copy branches of
    `GetVideoArguments` and `GetProgressiveVideoArguments` checked against
    Jellyfin, H.264 and HEVC (`hvc1`) sources with AC-3 audio.
  - P12.3b2 Dynamic HDR metadata on copies: ffmpeg's bitstream filter
    options (`SupportsBitStreamFilterWithOption`), the removal plan
    (`ShouldRemoveDynamicHdrMetadata`) in copy decisions when ffmpeg can
    do it (the native remuxer declines those jobs), the removal filters,
    and the Dolby Vision tags (`dvh1`/`hvc1`/`dav1`, `-strict -2`).
- P12.4 Software tone mapping (jellyfin-ffmpeg `tonemapx`) and subtitle
  burn-in arguments.
  - P12.4a Software tone mapping: `IsSwTonemapAvailable` (10-bit HDR,
    an ffmpeg with `tonemapx`), the HDR input properties and the
    `tonemapx` filter with the `Tonemapping*` encoding options.
  - P12.4b Subtitle burn-in: text subtitles (`subtitles=` with fonts and
    the fallback font folder, ADR 0022 charsets), picture subtitles
    (`overlay` in `-filter_complex`), `GetNegativeMapArgsByFilters`, the
    `-map` options of overlays and the subtitle `asetpts` shift.
    - P12.4b1 Picture subtitles (PGS, DVD, from the file or a sidecar):
      `overlay` in `-filter_complex` with the subtitle scaling
      (`GetGraphicalSubPreProcessFilters`), `GetNegativeMapArgsByFilters`,
      the sidecar as a second input, and the `-map` options.
    - P12.4b2 Text subtitles: `subtitles=` on the cached or sidecar file
      (ADR 0022 charsets as `charenc`), the fonts folder with the file's
      font attachments extracted natively (`GetAttachmentFolderPath`),
      `setpts`/`asetpts` for progressive streams.
- P12.3a6 Segment-parallel software encoding (ADR 0024), moved after
  P12.4: it needs a host with many cores to benchmark on (on the 2-core
  dev container two workers only doubled the time to the first segment,
  docs/performance.md). Several ffmpeg workers each encode a consecutive
  range of HLS segments for one playback, managed as one job
  (throttler, cleaner, kill timer, progress); behind a `transcoding.toml`
  setting, off by default; benchmark startup, seeking and x265/SVT-AV1
  real-time speed on a large source before deciding the default.
  The user asked for it on by default (2026-12-06): the worker count
  follows the cores, so small hosts keep one ffmpeg.
  - P12.3a6a The worker group in foxden-media: chunks of consecutive segments
    run by several ffmpeg workers behind one `TranscodingJob` (pause and
    stop keys to every worker, no new chunks while paused or stopping,
    the contiguous frontier as its progress, incomplete segments of
    interrupted chunks deleted, one exit), the chunk command
    (`-t`, `-start_number`, its own playlist and fMP4 header names).
  - P12.3a6b HLS integration: `SegmentParallelWorkers` (0 = from the
    cores) and `SegmentParallelChunkSeconds` in `transcoding.toml`,
    completeness and restarts from the chunks in `hls_transcode`, no
    speed learning or preset changes for groups; end-to-end tests
    (continuity across chunks, seeking, stopping).
- **Milestone M4 (MVP server):** every file in a movies/TV/music library plays
  in official clients (via ffmpeg where no native path exists yet).

### Phase 13: Metadata management (foxden-providers)
- P13.1 Refresh pipeline: re-read sidecars for an item/library, the
  `MetadataProvider` trait (local NFO provider is the only one enabled), provider
  ordering, locked fields; re-extracts embedded pictures for kinds that
  lost their folder artwork (docs/pitfalls.md, item images).
  - P13.1a Refresh options and scoped refreshes: `MetadataRefreshMode`
    and `RefreshOptions` (foxden-core); a refresh of an item and everything
    under it runs its library's scan with a `RefreshScope` that forces
    NFO reads (`FullRefresh`, `ReplaceAllMetadata`, first refresh and
    `AutomaticRefreshIntervalDays` under `Default`), replaces metadata
    from the NFO and the path with locked fields kept, and reprobes
    files for embedded pictures (`FullRefresh` images,
    `ReplaceAllImages`, which also drops NFO and embedded images);
    `ScanCoordinator::request_refresh` queues them for the next scan.
  - P13.1b The `MetadataProvider` trait with the local NFO provider, in
    the library's `LocalMetadataReaderOrder`, behind the local metadata
    step (foxden-providers keeps the registry).
- P13.2 `ItemUpdateController`: metadata editor writes DB overrides + locks
  (never files); `ItemRefresh`.
  - P13.2a `POST /Items/{itemId}/Refresh` queues a `RefreshScope`
    (`ScanCoordinator::request_refresh`) and answers 204.
  - P13.2b `POST /Items/{itemId}` (`UpdateItem`): the editable
    `BaseItemDto` fields, people, locks (cascading to children) and a
    series display order change queuing a replace-all refresh; DB only.
  - P13.2c `GET /Items/{itemId}/MetadataEditor` and
    `POST /Items/{itemId}/ContentType`.
- P13.3 `ItemLookupController` / `RemoteImageController` / RemoteSearch:
  wire-compatible responses that return empty results (there are no
  remote providers, ADR 0060).
- P13.4 Unmatched / missing-metadata report endpoint for the dashboard.
- P13.5 Scans honour `ServerConfiguration.ContentTypes` overrides (a
  folder of a mixed library resolved as shows, movies, ...), as
  `LibraryManager.ResolvePath`'s `GetContentTypeOverride` does (P13.2c
  stores and shows them); overridden folders are resolved as their own
  parts of the walked tree.
- There are no remote providers (ADR 0060).

### Phase 14: Sessions, realtime, tasks
- P14.1 WebSocket `/socket`: keep-alive, message types, session binding.
  - P14.1a The socket: upgrade on any path, token, keep-alive, the
    session bound to it (controller flags, ended with its last socket),
    sending to a session.
  - P14.1b The listeners and events: `SessionsStart`/`Stop` (periodic
    session lists), `UserDataChanged`, `LibraryChanged`,
    `RefreshProgress`, `ServerShuttingDown`/`Restarting`, `Sessions`.
    - P14.1b1 The session list listener (`SessionsStart`/`Stop`) and the
      session events behind it.
    - P14.1b2 `UserDataChanged` and `LibraryChanged`.
    - P14.1b3 `RefreshProgress`, `ServerShuttingDown`/`Restarting`.
- P14.2 Session reporting (`/Sessions/Playing*`), remote control commands.
  - P14.2a1 Playback reports on the session: the report routes find the
    caller's session (`GetSession`), set `NowPlayingItem` (the item DTO
    `GetItemInfo` builds, with the media source's streams and run time),
    `PlayState`, `PlaylistItemId`, `NowPlayingQueue` (and full items),
    `LastPlaybackCheckIn`, `LastPausedDate`; a stop clears them. User data
    for every user of the session. `PlaybackStart`/`Progress`/`Stopped`
    session events reach the session list listener.
  - P14.2a2 Automatic progress (a playing session's position moves on
    every 10 seconds between reports), the idle check (playback without a
    check-in for 5 minutes is stopped) and `NowViewingItem` (`/Viewing`).
  - P14.2a3 Remote control: `/Sessions/{id}/Playing`, `/Playing/{command}`,
    `/Command`, `/Command/{command}`, `/System/{command}`, `/Message`,
    sent over the session's WebSocket; the inactive-session stop
    (`InactiveSessionThreshold`).
    - P14.2a3a Playstate, general, system and message commands; the
      inactive-session stop.
    - P14.2a3b `Play`: item expansion (folders, by-name items, instant
      mix, shuffle), play access, next-episode autoplay.
- P14.2b Hide from Continue Watching / Next Up (our extension, the
  user's request 2026-12-07): `POST`/`DELETE /foxden/Users/{userId}/Items/
  {itemId}/Hidden` marks a series (or a movie or video, for Continue
  Watching) as dropped for that user; resume and next-up results leave
  it out until playback of it (or an episode of it) starts again, which
  clears the mark. Stock clients see the shorter lists; foxden-web gets the
  menu entry (P15.3).
- P14.2c Played by end credits (our extension, the user's request
  2026-12-07, a server setting, on by default): a stop past the start
  of an `Outro` media segment, or of a chapter named like an ending
  (Ending, ED, Credits, Outro), counts as played even under
  `MaxResumePct`, so anime with long endings move on to the next
  episode. Wire shapes unchanged (ADR 0012).
- P14.3 Scheduled tasks framework + `ScheduledTasksController`, activity log;
  the splashscreen task (`SplashscreenPostScanTask`: a poster collage as
  `<data>/splashscreen.png`, P9.4d serves it).
  - P14.3a The task framework (`TaskManager`, workers, Daily/Weekly/
    Interval/Startup triggers in `<config>/ScheduledTasks/<id>.js`, last
    results in `<data>/ScheduledTasks/<id>.js`, Jellyfin's task ids),
    `/ScheduledTasks` routes, and "Scan Media Library" as the first task
    (the scan coordinator's own interval goes).
  - P14.3b Task events over the WebSocket (`ScheduledTasksInfoStart`/
    `Stop`, `ScheduledTaskEnded`) and the activity log (table, entries
    route, `ActivityLogEntryStart`/`Stop`, the entries Jellyfin writes
    for sessions, logins and tasks).
    - P14.3b1 Task events over the WebSocket.
    - P14.3b2 The activity log: table, `/System/ActivityLog/Entries`,
      `ActivityLogEntryStart`/`Stop`.
    - P14.3b3 The entries Jellyfin writes (sessions, logins, playback,
      tasks, users).
  - P14.3c The maintenance tasks (clean transcode, cache, logs, activity
    log) and the splashscreen task.
    - P14.3c1 The maintenance tasks.
    - P14.3c2 The splashscreen task.
    - P14.3c3 The log archive (user request, ADR 0028): old logs are
      compressed into one zstd archive instead of deleted, still listed
      and served by `/System/Logs`.
- P14.4 Remaining admin endpoints: Configuration, Environment, Devices,
  Dashboard, Backup (our own format), ClientLog.
  (Devices is done since P4/P8.) Split:
  - P14.4a Configuration (`/System/Configuration`, the named
    configurations Jellyfin registers: network, encoding, branding,
    metadata, xbmcmetadata, subtitles, livetv, database; default metadata
    options; branding update), with Jellyfin's side effects on save.
  - P14.4b Environment: the directory browser (drives, folder contents,
    parent path, path validation, network shares, default browser).
  - P14.4c Small leftovers: `/web/ConfigurationPage(s)` (no plugins: empty
    list, 404), `POST /ClientLog/Document`, `POST
    /Sessions/{sessionId}/Viewing` (`DisplayContent`), `POST
    /Users/ForgotPassword` and `/Pin`.
  - P14.4d Backup in our own format (ADR 0029: zip with Jellyfin's
    manifest, tables as PostgreSQL `COPY` text, configuration and data).
    - P14.4d1 Create, list and read backups (`/Backup`, `/Backup/Create`,
      `/Backup/Manifest`).
    - P14.4d2 Restore at restart (`/Backup/Restore`).
- P14.5 Live TV and plugin channels out of scope (ADR 0030, the user's
  decision): every LiveTv and Channels operation answers as an
  unconfigured Jellyfin does.

### Phase 15: Skip segments and web client (foxden-web, Leptos islands, ADR 0007)
Planned with the user on 2026-12-07 (music redesign, community
quality-of-life requests, Crunchyroll-style intro skipping). Server work
for skipping comes first; then the web client. The client layout follows
jellyfin-web's overall look where it works and departs where the user
asked (music); components are rewritten, not transliterated. Targets:
fast first paint and small pages on weak mobile connections, modest
memory, a modern feel.
- P15.1 Skip segments from chapter names (server): intro and outro media
  segments inferred from chapter names (Opening/OP/Intro, Ending/ED/
  Credits, also Recap and Preview where named), stored per item on scans;
  `GET /MediaSegments/{itemId}` (Jellyfin 10.10 media segments).
- P15.2 Skip segments from audio (server, ADR first): per season, find
  the audio that repeats across episodes near the start (intro) and the
  end (credits); boundaries snapped to keyframes; a scheduled task and
  detection after scans; chapter segments win over detected ones. An
  optional AniSkip lookup stays out unless the user asks (it calls an
  outside service).
- P15.3 Prototype: poster grid, details page and a player island; measure
  page weight and first paint on a throttled connection; settle the
  `ssr`/`hydrate` crate layout and the layer table (ADR if it changes).
  - P15.3a Layout (ADR 0032): `foxden-web` features `ssr`/`hydrate`,
    `cargo xtask web-build`, pages over the API router in process, sign-in
    cookie, the poster grid under `/foxden/web/`, one small island.
  - P15.3b Details page and the player island; measure page weight, first
    paint and hydration on a throttled connection (headless Chrome) and
    the in-process API cost; record the results.
- P15.4 App shell, routing (islands router), theme (SCSS → plain CSS), i18n
  loader for strings, service worker (app shell, recent pages, images).
  The client moves from `/foxden/web/` to `/web/`, taking jellyfin-web's place
  (user decision 2026-12-07); desktop apps that load `/web/` from the
  server show ours.
  - P15.4a Address: the client serves `/web/` (`--webdir` is its site
    folder; jellyfin-web's static serving goes); the server's `BaseUrl`
    reaches the pages (`<base href>`, redirects, cookie path);
    jellyfin-web's addresses (`/web/index.html`, `#/details?id=` and other
    hash routes) lead to our pages; `robots.txt`, icon; pages are
    `Cache-Control: private, no-cache`.
  - P15.4b Theme and shell: the layout (top bar, library drawer, user
    menu), the theme as a cacheable versioned style sheet, icons.
  - P15.4c Strings: jellyfin-web's translations, chosen by the user's
    culture or `Accept-Language`, loaded per page.
  - P15.4d Navigation that keeps islands alive (our own page swapper with
    a dock for a playing player, ADR 0033; not Leptos's islands router)
    and the service worker.
- P15.5 Data layer: server-side reads through the API router (ADR 0032);
  the islands' API client (web-sys fetch, small report structs rather
  than `foxden-model` DTOs, for package size); sign-in that returns to the
  page asked for, and Quick Connect without script.
- P15.6 Home screen sections, cards; images as `<picture>` with JXL, WebP
  and JPEG sources sized per card (`srcset`), blurhash placeholders, lazy
  loading; caching (ETag, `Cache-Control`) and Brotli from P20.2/P20.3
  pulled forward here. The home sections refresh as soon as the server
  reports a change (`UserDataChanged` over the WebSocket, P14.1b2).
  - P15.6a Sections: My Media tiles, Continue Watching (landscape cards
    with progress), Next Up, Latest per library; scrolling rows; played
    and progress marks on cards.
  - P15.6b Images: `srcset` widths per card (the server already picks
    JXL, WebP or JPEG by `Accept` with `Vary: Accept`, so no `<picture>`
    sources); placeholders coloured from the blurhash.
  - P15.6c Compression (zstd, Brotli, gzip for text, JSON and WASM,
    never media) and ETag/304 for pages, from P20.2/P20.3 (images
    already had long-lived caching).
  - P15.6d Home refresh on `UserDataChanged` (WebSocket).
- P15.7 Library views (movies, TV, music) with sort/filter; paged and
  virtualized grids.
  - P15.7a Tabs per library type, sort, order and status as a GET form
    (applied at once with the page script), first-letter links, pages
    of 100 with `content-visibility` cards (jellyfin-web's sort options
    and queries).
  - P15.7b Genre browsing (movies, shows, albums) and music artists.
- P15.8 Item details pages (movie, series, season, episode, album,
  artist); show and season pages also list directors, writers and season
  years. What each page shows and the queries behind it follow
  jellyfin-web's `itemDetails` and `itemsByName`.
  - P15.8a Movies and other videos: the details layout (logo or name,
    original title, facts, tagline, overview; genres, directors, writers
    and studios as links; tags; external links), actions as POST forms
    that work without script (play or resume, mark played, favourite;
    the page script sends them in place), cast and crew with photos,
    guest stars, special features, more like this (the server's
    similar items routes, `GetSimilarItems`, come with it).
  - P15.8b TV: series pages (seasons with their years, next up), season
    pages (the episode list with overviews and played marks), episode
    pages (series and season links, more from this season); series and
    season pages list the directors and writers credited on their
    episodes. Folders open as item pages instead of library listings.
  - P15.8c Music: album pages (the track list with discs, artists where
    they differ from the album's, more from the artist, similar albums),
    artist pages (albums by date, appears on, similar artists), track
    pages; P15.10 redesigns them.
  - P15.8d People, genres, studios and collections: person pages (born,
    died, birthplace, their items by type), genre and studio pages
    (items by type), collection pages (items grouped by type).
  - P15.8e (server, found in P15.8c) Folder values from their children,
    as Jellyfin's metadata services set them after a refresh: premiere
    date and production year (`EnableUpdatingPremiereDateFromChildren`:
    albums, series, seasons, collections), cumulative run time
    (`SupportsCumulativeRunTimeTicks`), and genres, studios and parental
    rating where a service enables them; album pages then show the year
    and length.
- P15.9 Video player island: `<video>` + native HLS or our MSE loader
  (Rust, web-sys; no hls.js), OSD, subtitle tracks, audio tracks, progress
  reporting, recovery from network drops. The first frame waits for the
  selected external subtitle track (and the ASS renderer and fonts), with
  a timeout (ADR 0021). Skip segments: a "Skip intro" / "Skip credits"
  prompt, or automatic skipping per segment type as the user chooses;
  "Up next" shown when the credits start. Subtitle styling (size,
  position, font, outline, shadow) and chapter navigation.
  Desktop apps (Jellyfin Media Player, Jellyfin Desktop) that load our
  client from `/web/`: detect their native shell and hand playback to
  their MPV player through their documented client API
  (`for-web-developers.md`, `client-api.md` in their repositories), so
  they keep MPV's format support (user request 2026-12-07).
  - P15.9a Playback decisions (ADR 0034): the island starts on demand,
    builds a device profile from the browser's codec support, asks
    `PlaybackInfo`, plays directly (`stream.{container}?Static=true`) or
    the HLS transcoding URL where the browser has native HLS, and
    reports what it actually plays (play method, source, stream indexes;
    the transcode stopped on stop).
  - P15.9b Our MSE loader for browsers without native HLS: master and
    media playlists, fMP4 segments appended with back-pressure and a
    buffer limit, seeking, retries and recovery after network drops.
  - P15.9c Theatre view and OSD: the player fills the window over the
    shell; play/pause, seek bar with chapter marks, time, volume,
    fullscreen, keyboard; audio and subtitle menus (a new `PlaybackInfo`
    when a change needs another stream), resume or start over.
  - P15.9d Subtitles: WebVTT text tracks, image tracks burned in by the
    server, the ASS/SSA renderer (decision recorded in ADR 0034), the
    first frame held until the selected track is ready (ADR 0021) with
    a timeout, subtitle styling.
  - P15.9e Skip segments (prompts or automatic skipping per type, the
    user's choice) and "Up next" when the credits start, with the next
    episode's countdown.
  - P15.9f Desktop apps: detect Jellyfin Media Player / Jellyfin Desktop's
    native shell and hand playback to their MPV player.
  - P15.9g ASS/SSA rendered by our own code (the user's choice on
    2026-12-08 over JASSUB, which is too large): Rust in WASM parses the
    script and works out timing, positions, styles and animation; the
    browser draws the text on a Canvas 2D layer over the video with its
    own text shaping, using the fonts embedded in the file (attachments,
    loaded with the FontFace API) and its own fonts as fallback. Covers
    styles, colours, outlines, shadows, alignment and margins, `\pos`,
    `\move`, `\fad`, rotation and scaling, karaoke colours; vector
    drawings and complex clips may fall short, and burn-in stays the
    fallback. A lazy chunk (P15.10f), loaded only when an ASS track
    plays. Done after P15.10f, in two parts:
    - P15.9g: the server's attachments endpoint; ASS/SSA asked for as
      External files (burn-in on the viewer's `subtitleburnin` setting
      or after a failure); the parser (script info, styles, events,
      override tags); layout and static drawing (styles, colours and
      alpha, bold/italic/underline/strikeout, outlines and shadows,
      BorderStyle 3 boxes, alignment, margins, wrapping, `\pos`,
      scaling and spacing, `\fn`/`\fs`, `\r`, `\be`/`\blur`), `\fad`/
      `\fade` and `\move`; embedded fonts through FontFace.
    - P15.9h: `\t` transforms, rotation (`\frz`/`\frx`/`\fry`, `\org`,
      `\fax`/`\fay`), karaoke (`\k`, `\kf`, `\ko`), `\clip`/`\iclip`
      rectangles, and collision handling between lines (Layer, libass's
      stacking).
- P15.10 Music, redesigned rather than borrowed from video: a persistent
  mini player and a full Now Playing view with the queue beside it (drag
  to reorder, play next / play later, history); artist pages with albums
  grouped by type and top tracks, album pages as track lists with discs,
  a dense sortable songs table; gapless playback (next track preloaded)
  and optional crossfade; endless play from Instant Mix when the queue
  ends; system media controls (Media Session API).
  Split (ADR 0035):
  - P15.10a The music player island in the shell (kept across page swaps,
    restored after a reload from the queue in local storage), the mini
    player bar (cover, title, artist, play/pause, previous/next, seek,
    volume), "Play" on albums, artists and tracks and on each track row,
    `PlaybackInfo` per track with the audio device profile, the session
    reports.
  - P15.10b The Now Playing view: large cover, the queue beside it (drag
    to reorder, remove, play next / play later from any track or album
    menu, history of what played), shuffle and repeat; "Play" on
    playlists.
  - P15.10c Artist pages with albums grouped by type (albums, singles and
    EPs, compilations, appears on) and top tracks; a dense sortable songs
    table for music libraries.
  - P15.10d Gapless playback (the next track preloaded on a second
    element), optional crossfade, endless play from Instant Mix, system
    media controls (Media Session API).
  - P15.10e Desktop apps: audio through their mpv (ADR 0034's P15.9f
    note), with the same queue and bar.
  - P15.10f Lazy islands with wasm-split (approved by the user on
    2026-12-08): the video and music players' code loads only on pages
    that need it; the tool installed and run by `cargo xtask web-build`.
- P15.11 Home and navigation comfort: home sections chosen and ordered by
  drag and drop; an optional single row merging Continue Watching and
  Next Up; the Continue Watching and Next Up menus get "Stop tracking
  this series" (P14.2b, undone by playing it again) and one-click "Mark
  as watched" (stock `POST /UserPlayedItems/{itemId}`, after which Next
  Up shows the following episode at once); keyboard shortcuts.
  - P15.11a The Continue Watching and Next Up cards' menu: "Mark
    played" and "Stop tracking this series" (or "Remove from Continue
    Watching" for a film), plain forms posted in place.
  - P15.11b Home sections chosen and ordered (jellyfin-web's
    `homesection0`.. display preferences) with drag and drop, and the
    optional merged Continue Watching and Next Up row.
  - P15.11c Keyboard shortcuts.
- P15.12 Search, favourites, user settings; selecting several items to
  mark watched or unwatched; a sleep timer that stops after N episodes;
  spoiler protection (per user: blur unwatched episode images and hide
  their descriptions).
  - P15.12a Search page (`/web/search?q=`), results grouped and ordered
    as jellyfin-web's search, a search button in the top bar, `/` and
    `s` open it, results follow typing.
  - P15.12b Favourites page, grouped by type as jellyfin-web's.
  - P15.12c User settings pages beside the home screen's, stored as
    jellyfin-web stores them: c1 the server-stored playback and
    subtitle settings (languages, default tracks, remembered choices,
    next episode, "Up next", skip lengths, subtitle mode), used by our
    player; c2 the per-browser ones (`subtitleburnin`, bitrate limits,
    our subtitle size) and display (language).
  - P15.12d Selecting several items to mark watched or unwatched.
  - P15.12e Sleep timer: stop after N episodes (ours, ADR).
  - P15.12f Spoiler protection (ours, ADR).
- P15.13 Startup wizard and admin dashboard (users, libraries, playback,
  scheduled tasks, logs, devices, backups). The About page names the JPEG
  XL backend; a `jxl-rust` build shows its AGPL-3.0 licence and a source
  link (ADR 0008).
  Pages follow jellyfin-web 10.11.11's dashboard (`apps/dashboard`) and
  wizard (`apps/wizard`) for what they show and which API calls they
  make; plain server-rendered forms, islands only where a page must
  react live. Live TV, plugins, branding and trickplay pages are left
  out (ADR 0030; no trickplay yet).
  - P15.13a Dashboard shell: `/web/dashboard` for administrators only
    (others get 403), a drawer entry and the dashboard's own section
    list; the home page: server name and version, active sessions,
    latest activity, scan all libraries, restart and shut down; the
    About block with the JPEG XL backend (ADR 0008).
  - P15.13b General settings (server name, display language, cache and
    metadata folders, Quick Connect, scan and image concurrency) and
    networking (`network` named configuration: ports, base URL, remote
    access, LAN subnets).
  - P15.13c Users: list, add (name, password, library access), delete.
  - P15.13d One user's pages: profile (name, administrator and policy
    switches), library access, parental control, password.
  - P15.13e Libraries: list, add (name, type, folders through the
    folder browser), rename, remove, folders, scan; the per-library
    options jellyfin-web's editor shows that we honour; the metadata
    language and country (jellyfin-web's Libraries > Metadata page).
  - P15.13f Startup wizard (`/web/wizard/...`): language, first user,
    libraries (P15.13e's form), metadata language and country, remote
    access, finish; every page sends the browser there until it is
    completed.
  - P15.13g Playback settings: resume, streaming, transcoding (the
    `encoding` named configuration's fields we use).
  - P15.13h Scheduled tasks (list, run, stop, a task's triggers) and the
    activity log.
  - P15.13i Logs (list and view), devices (list, rename, delete) and API
    keys.
  - P15.13j Backups: list, create, restore.
- **Milestone M5 (MVP):** our server + our web client cover the MVP scope.
- Later (after M5, with the user): watchlist and viewing statistics,
  synced lyrics (needs the lyrics endpoints), switching between signed-in
  users, offline viewing in the browser.

### Phase 16: GPU pipeline (foxden-gpu, foxden-placebo-sys)
Vulkan Video + libplacebo, zero-copy on the GPU. Bitstream parsers come from
`cros-codecs` (BSD-3) or are written in `foxden-gpu`; `vk-video` is reference
material. Driver support (Mesa): H.264/HEVC decode+encode on AMD and Intel;
AV1 decode (AMD, Intel Mesa 25+); VP9 decode (Mesa 25.2+); AV1 encode on
AMD RDNA3+ and NVIDIA only.
Prerequisite (user apply bundle): `/dev/dri` passed into the agent container,
Mesa Vulkan drivers, Vulkan validation layers and libplacebo dev files in the
image. Tests use tiny clips only (the GPU also runs the main model).
- P16.1 Device setup (vulkanalia, ADR 0041; the plan first named ash,
  whose last release lacks AV1 encode and VP9 decode): find a queue with
  video decode/encode, query codec capabilities per profile, expose them
  to the backend chain.
- P16.2 `foxden-placebo-sys`: bindgen over the libplacebo headers we use (Vulkan
  import, `pl_render_image`, tone mapping, overlays), minimal safe wrapper.
- P16.3 H.264 decode: SPS/PPS/slice parsing, DPB management, decode to
  Vulkan images (a/b).
  - P16.3a Stream state (CPU only): cros-codecs (BSD-3, `codec` module
    only, no features) parses SPS/PPS/slice headers and provides the DPB
    building blocks; foxden-gpu's own decode loop (cros-codecs' stateless
    decoder as reference) computes POC and frame numbers, marks and
    bumps references and yields per picture what Vulkan Video needs (std
    picture info, references with their DPB slots, slice offsets) plus
    the output order. Progressive only: interlaced streams are declined
    (next backend). Fixtures: tiny Annex B streams from jellyfin-ffmpeg
    (`scripts/gen-video-fixtures.sh`, Baseline, High with B-frames and
    several references, several slices, CAVLC and CABAC, a cropped size,
    an interlaced one to decline)
    with ffmpeg's per-frame checksums.
  - P16.3b Vulkan decode: session and parameters objects, DPB and
    output images (NV12), bitstream buffer, command recording and
    synchronisation; decoded frames read back and compared with
    jellyfin-ffmpeg's decode bit for bit.
- P16.4 libplacebo stage: scale + colour conversion of decoded images.
- P16.5 H.264 encode: session, rate control (CBR/VBR), bitstream output into
  the HLS packager. **Milestone M6:** H.264 → H.264 GPU transcode end to end.
  (a/b)
  - P16.5a Encoder (foxden-gpu): Vulkan Video H.264 encode session, SPS/PPS
    with VUI, IDR and P pictures, CBR/VBR/constant QP, input pictures
    rendered by the libplacebo stage; checked by decoding the stream
    again (PSNR against the input, bitrate near its target).
  - P16.5b Transcode path: demux (foxden-probe) → `H264Stream` → decode →
    stage → encode → the HLS packager, timestamps carried through;
    `GpuBackend` accepts H.264 → H.264 jobs within the device's limits.
    Milestone M6. Split:
    - P16.5b1 Segment producer (foxden-media `GpuTranscode`): one HLS segment
      (fMP4 or MPEG-TS) per call, video decoded from the keyframe before
      it and encoded from a keyframe, audio copied as the remuxer does.
    - P16.5b2 Serving: `GpuBackend` accepts the jobs `GpuTranscode`
      checks (and the device takes), foxden-api serves their playlists and
      segments through it, the device shared between requests.
- P16.6 HEVC decode (Main, Main10). (a/b/c)
  - P16.6a HEVC stream state (foxden-gpu, CPU only): `foxden_gpu::hevc`
    (parameter sets, picture order counts, reference picture sets, DPB
    and output order over cros-codecs' parser), checked against
    jellyfin-ffmpeg's output order on `testdata/video` HEVC fixtures.
  - P16.6b Vulkan HEVC decode: session and parameters (VPS/SPS/PPS),
    NV12 and P010 output, decoded frames compared with jellyfin-ffmpeg's
    bit for bit.
  - P16.6c GPU transcodes from HEVC sources (8-bit SDR; 10-bit through
    P010 in the stage; HDR waits for P16.7). (c1/c2)
    - P16.6c1 the stage renders any decoder's picture (`DecodedImage`),
      P010 included (foxden-gpu).
    - P16.6c2 `GpuTranscode` decodes HEVC sources and the backend chain
      sends 8/10-bit SDR HEVC jobs to it (foxden-media).
- P16.7 HDR → SDR tone mapping (libplacebo, BT.2390 default) + Dolby Vision
  profile 8 handling. (a/b/c)
  - P16.7a the stage tone maps (foxden-gpu): HDR10 static metadata from HEVC
    SEI messages, `PictureColour`, Jellyfin's algorithms without peak
    detection; compared with ffmpeg's libplacebo filter on the same
    libplacebo (ADR 0050).
  - P16.7b `GpuTranscode` takes PQ and HLG HEVC sources with the
    configured algorithm (foxden-media).
  - P16.7c Dolby Vision profile 8 sources as their HDR10/HLG base layer
    (or with RPU reshaping where libplacebo can apply it).
- P16.8 AV1 and VP9 decode. (a/b/c/d)
  - P16.8a AV1 stream state (foxden-gpu, CPU only): `foxden_gpu::av1` over
    cros-codecs' AV1 parser (OBUs, sequence and frame headers, tile
    groups), the eight reference frame slots mapped to DPB slots, hidden
    frames and `show_existing_frame` for the output order; checked
    against jellyfin-ffmpeg's output on `testdata/video` AV1 fixtures
    (SVT-AV1).
  - P16.8b Vulkan AV1 decode (Main, 8 and 10 bits): session parameters
    from the sequence header, picture info from the frame header, NV12
    and P010 output, compared with jellyfin-ffmpeg's decode bit for bit;
    film grain declined or left to the stage (decided there).
  - P16.8c VP9 (profile 0 and 2): stream state (superframes, hidden
    frames, reference slots) over our own uncompressed header parser
    (cros-codecs' panics and misreads segmentation, ADR 0053) and Vulkan
    VP9 decode, bit-exact likewise; driver faults declined.
  - P16.8d GPU transcodes from AV1 and VP9 sources. (d1/d2)
    - P16.8d1 foxden-media takes AV1 and VP9 sources (MP4, Matroska/WebM)
      on the GPU path and the backend chain checks the device's AV1/VP9
      decode; AV1 HDR metadata OBUs are read for tone mapping.
    - P16.8d2 AV1 film grain applied by the libplacebo stage from the
      frame's parameters (the decoder gives the reconstruction, ADR
      0052).
- P16.9 HEVC encode; AV1 encode where the device supports it. (a-d)
  - P16.9a HEVC (Main) encode in foxden-gpu: the encode pieces made
    codec-generic (settings, limits, rate control, session parameters),
    VPS/SPS/PPS from the device's block sizes, P pictures with one
    reference as for H.264; checked by decoding the stream with ffmpeg.
  - P16.9b foxden-media: HEVC output on the GPU path when the job asks for
    it (fMP4 `hvcC` sample entry, MPEG-TS), the backend chain checking
    the device's HEVC encode.
  - P16.9c AV1 encode where the device supports it: c1 foxden-gpu
    `Av1Encoder` (frames coded at the picture size only when it is whole
    blocks of the device's alignment), c2 foxden-media AV1 output (fMP4
    `av01`/`av1C`).
  - P16.9d The H.264 encode's damaged block (docs/pitfalls.md, "Vulkan
    H.264 encode"): find whether our encode parameters or RADV cause
    it, fix or work around it, and check H.264 output pictures against
    their inputs block by block. RADV's (Mesa MR 47259, verified by
    building it); left: note the first Mesa release with the fix.
- P16.10 Subtitle overlay: PGS/VobSub bitmaps and our text renderer (P17.6)
  through libplacebo overlays. Until a part lands, `GpuTranscode::check`
  declines jobs burning that subtitle in, so ffmpeg burns it. (a-e)
  - P16.10a PGS decoding (foxden-media `subtitles`): display sets (PCS, WDS,
    PDS, ODS with fragments, END), RLE objects and YCbCr palettes into
    RGBA bitmaps placed on the presentation canvas, with show and clear
    times; checked against jellyfin-ffmpeg's `pgssub` decode overlaid on
    a black canvas.
  - P16.10b VobSub (`dvd_subtitle`) decoding: SPU packets (control
    sequences, interlaced 2-bit RLE) with the palette and size from the
    track's `.idx`-style private data; checked likewise.
  - P16.10c libplacebo overlays in the stage (foxden-gpu): `PlaceboStage`
    draws RGBA bitmaps given in output coordinates over the frame (after
    scaling and tone mapping, as ffmpeg's `overlay` follows the main
    chain); compared with ffmpeg's overlay on the same frames.
  - P16.10d foxden-media burns embedded PGS and VobSub tracks in on the GPU
    path: the subtitle track demuxed with the video, its canvas scaled
    to the output as Jellyfin's graph does, each frame drawn with the
    bitmaps showing at its time; sidecar `.sup`/`.sub` files after.
  - P16.10e Text subtitles through the P17.6 renderer (ADR 0058): the
    job's subtitle file (found by the segment route as for ffmpeg)
    through `BurnInScript` into `foxden_ass::AssRasterizer` at the output
    size, the media's attachments as fonts; formats `BurnInScript`
    leaves out and hosts without fonts stay with ffmpeg.
- P16.11 Moved to Phase 19 (2026-12-09): trickplay and chapter images do
  not exist before then, so their GPU frame source is built with them.

### Phase 17: Native audio, subtitles and the conformance harness
Each codec sits behind our trait (section 3.2) and is enabled only after it
passes the harness. Licences checked by cargo-deny. Apache-2.0 crates are
allowed under GPL-3.0 (ADR 0002), so `truehd` (Apache-2.0) is a candidate
TrueHD decoder, gated on the harness like every other codec.
- P17.1 Conformance harness: test-vector runner, PSNR/SNR comparison against
  jellyfin-ffmpeg output, encoder round-trip floor; results in
  `docs/codec-status.md` (generated). Split (ADR 0040):
  - P17.1a New L1 crate `foxden-audio` (may depend on foxden-core only): the
    codec ids, `AudioSpec` (rate, channels), `PcmBuffer` (interleaved
    f32 on ffmpeg's integer-to-float scale), the `AudioDecoder` and
    `AudioEncoder` traits, and `signal_compare` (lag search, SNR per
    channel, bit-exactness, length difference) with unit tests on
    synthetic signals. Layer table, PLAN sections 2 and 3.1.
  - P17.1b The decoder harness in foxden-media (`conformance_case`): each
    case is an audio stream of a `testdata/media` clip (or an official
    vector), demuxed by foxden-probe, decoded by a native decoder and
    compared with jellyfin-ffmpeg's `f32le` decode of the same stream
    against the codec's floor (lossless: bit-exact; lossy: SNR floor
    after alignment, length within one frame); a test decoder proves the
    runner. Skipped without jellyfin-ffmpeg, as other ffmpeg tests are.
  - P17.1c The encoder side, split in two:
    - P17.1c1 The encoder harness (foxden-media `EncoderCase`): a
      deterministic test signal, our encoder's packets written as a file
      jellyfin-ffmpeg reads (WAV, ADTS, FLAC, self-framed raw streams;
      Ogg and MP4 come with the codecs that need them), decoded back and
      compared: lossless bit-exact, lossy within 1 dB of jellyfin-ffmpeg's
      own encoder at the same bit rate, the bit rate within 10 %. A native
      PCM encoder proves it.
    - P17.1c2 `cargo xtask codec-status` writing `docs/codec-status.md`
      (and `--check`), and `foxden_audio::enabled` listing the codecs the
      backend chain may use, which a test keeps in step with the status
      file.
- P17.2 Decoders: symphonia (MP3, AAC, FLAC, Vorbis, ALAC, PCM) +
  `opus-decoder` (Opus, pure Rust). PCM is our own (P17.1b). Split:
  - P17.2a `testdata/codecs/` for harness-only clips (Matroska copies of
    streams the probe fixtures hold only in Ogg or raw files;
    `scripts/gen-codec-vectors.sh`), scanned with `testdata/media`; the
    symphonia wrapper (`symphonia_decoder`, one module for every
    symphonia codec) with MP3 and MP2.
  - P17.2b FLAC, ALAC and Vorbis through the wrapper (their extradata
    from Matroska and MP4 as symphonia wants it).
  - P17.2c AAC through the wrapper (what symphonia lacks, such as SBR,
    stays on ffmpeg: the decoder declines those streams).
  - P17.2d Opus with `opus-pure` (channel mapping, pre-skip; it replaced
    `opus-decoder`, which panics on an overflowing shift in debug builds).
- P17.3 Decoders: `oxideav-ac3` (AC-3, E-AC-3) and `oxideav-dts` (DTS core;
  DTS-HD MA is transcoded from its embedded core). Split:
  - P17.3a AC-3 and E-AC-3 with `oxideav-ac3`.
  - P17.3b DTS core with `oxideav-dts` (DTS-HD streams decoded from their
    core; no DTS-HD clip, as jellyfin-ffmpeg cannot make one).
- P17.4 Encoders: Opus (`unsafe-libopus` now; switch to `opus-pure` if it passes
  the harness), FLAC (`flacenc`). Split:
  - P17.4a FLAC with `flacenc` (frames and STREAMINFO for the native
    FLAC file the harness writes).
  - P17.4b Opus with `opus-pure`, already the decoder (it encodes too,
    so it is tried first), written to Ogg by its `OggOpusWriter`.
- P17.5 AAC-LC encoder (`oxideav-aac`), gated on the harness.
- P17.6 Text subtitle renderer for burn-in (ADR 0058: cosmic-text +
  tiny-skia over the ASS model foxden-web already has; `rassa` was evaluated
  and not taken). Split:
  - P17.6a New L1 crate `foxden-ass`: foxden-web's browser-independent ASS code
    (script, override tags, styled text, animation, layout, collisions,
    transforms, colours, font names) moves there unchanged with its
    tests; foxden-web depends on it.
  - P17.6b `foxden-ass` raster backend (feature `raster`): fonts from the
    system (fontdb) and the video's attachments, `TextMeasure` and the
    drawing of runs (fill, outline, shadow, BorderStyle 3 boxes, blur,
    clips, transforms) with cosmic-text and tiny-skia into RGBA bitmaps
    for a moment of the script; checked against jellyfin-ffmpeg's
    `subtitles=` burn-in as ADR 0036 checked the browser (glyph
    placement, mean difference).
  - P17.6c The file burn-in reads (a sidecar or the extracted track:
    SubRip for every embedded text codec but ASS/SSA) becomes the ASS
    script ffmpeg's `subtitles=` filter gives libass: SubRip and WebVTT
    through ports of libavformat's demuxers and libavcodec's decoders
    under its default header, ASS/SSA as they are; other sidecar formats
    stay with ffmpeg. Checked against jellyfin-ffmpeg's `-c:s ass`.

- P17.7 Native audio transcode path in the backend chain (decode → resample
  → encode → packager), replacing ffmpeg for audio-only jobs. Includes the
  stereo downmix matrices of ADR 0011, checked by the harness against
  jellyfin-ffmpeg's output for each algorithm. Split:
  - P17.7a Channel mixing (foxden-audio `ChannelLayout`, `ChannelMixer`):
    swresample's `-ac` matrix (`swr_build_matrix2` with its defaults)
    and the ADR 0011 `pan` matrices (parsed from the filters foxden-media
    already writes, 7.1 in two stages), with the `volume` boost, mixed
    in f32 in swresample's order; bit-exact with jellyfin-ffmpeg on f32
    multichannel input for every algorithm and the common layouts.
  - P17.7b Sample-rate conversion (foxden-audio `Resampler`): a port of
    swresample's default resampler (Kaiser-windowed sinc, filter size
    32, phase shift 10, linear interpolation, exact rationals), checked
    against `-ar` on the harness signal.
  - P17.7c AAC encoding: oxideav-aac's unreleased master (real-time
    speed) behind `NativeAacEncoder` with ffmpeg's low-pass, and the
    encoder harness's lossy floor rewritten around damage instead of
    likeness to ffmpeg (ADR 0040 note); AAC encoding enabled.
  - P17.7d `AudioTranscode` (foxden-media): packets → native decoder → mixer
    → resampler → native encoder with ffmpeg's frame sizes, priming and
    timestamps, for one stream from any start; checked end to end
    against the source mixed and resampled as ffmpeg does.
  - P17.7e HLS: audio-only jobs and jobs copying the video with the
    audio transcoded (the remuxer's and the GPU path's audio track),
    when the output codec's native encoder is enabled; each segment
    encoded from a pre-roll before its start so segments join without
    gaps. Other output codecs (MP3 until an encoder passes the harness)
    stay with ffmpeg.
- Still on ffmpeg after this phase: hosts without Vulkan Video, MPEG-2, VC-1,
  MPEG-4 ASP, VP8, TrueHD (unless a separate AC-3 track exists).

### Phase 18: Importer
A one-time import of a Jellyfin 10.11 installation (its program data
folder: `data/jellyfin.db`, the config XML, `root/default`, the metadata
folder) into an empty Foxden database, keeping Jellyfin's item ids,
so clients, user data and images carry over (ADR 0059). Split:
- P18.1 Fixture and source: `scripts/gen-jellyfin-fixture.sh` runs the
  official Jellyfin 10.11.11 container over `testdata/media`, drives it
  through its API (wizard, two users, libraries, a scan, played and
  favourite marks, a playlist, a collection, an edited and locked item,
  an uploaded image, an API key) and keeps the program data folder as
  `testdata/jellyfin-10.11/` (small; regenerable). New L3 crate
  `foxden-import` (rusqlite, bundled SQLite): `JellyfinSource` opens the
  folder read-only (WAL included), checks the migration history (refuses
  an unmigrated or newer database), resolves `%AppDataPath%` /
  `%MetadataPath%` and maps path prefixes (`PathMap`: the old install's
  folders and media roots to this host's). `foxden-server import <folder>
  [--map old=new]... [--dry-run]` reports what it found, per table.
- P18.2 Configuration and libraries: config XML (system, encoding,
  network, branding, metadata, xbmcmetadata, livetv, subtitles) to our
  TOML files through the wire DTOs (foxden-api `config_store`, keys kept);
  libraries from `root/default/<Name>` (`options.xml` with its
  `PathInfos`, `.mblink`, `<type>.collection`) to `libraries` with
  Jellyfin's library ids.
- P18.3 Users and security: users (password hashes as they are),
  permissions, preferences (comma lists split), access schedules,
  profile images (copied), API keys, devices (tokens hashed; sessions
  survive), device options, the four display preference tables merged
  into `display_preferences`, the activity log.
- P18.4 Items, split:
  - P18.4a `BaseItems` to `items` and its side tables: type names to
    kinds, the `Data` JSON's subtype fields, `|` lists, ancestors,
    provider ids, locked fields, item values, people (the `Peoples` map
    and the Person items).
  - P18.4b Media data: streams, attachments, chapters, keyframes,
    media segments, trickplay infos; file facts so the next scan does
    not reprobe unchanged files.
  - P18.4c Images: `BaseItemImageInfos` (order kept), files under the
    metadata folder copied (hard-linked when on the same file system)
    into ours, chapter and trickplay images; images beside the media
    stay where they are.
- P18.5 User data and lists: `UserData` by `CustomDataKey` (detached
  rows reattached where the key matches, else dropped and counted),
  playlists and collections from `LinkedChildren` (members, owner,
  shares, open access).
- P18.6a `foxden import` runs every step (database, then
  configuration files) into the server's folders and database; a user
  guide (docs/importing.md).
- P18.6b End to end: the fixture imported into a fresh database; the
  server's answers for its users (views, items, user data, images,
  playback info, playlists) compared with what the Jellyfin container
  answered for the same requests (recorded by the fixture script), and a
  scan afterwards changes nothing.
- P18.6c The playlists view as Jellyfin shows it: a `UserView` of each
  user's own (`UserView.IsUserSpecific`, `GetNamedView`'s
  `38_namedview_` id) whose items are the playlists folder's, usable as a
  parent, an item and an image owner; the P18.6b comparison then checks
  that view's id and type too.

### Phase 19: Post-MVP features
SyncPlay, books and photos, lyrics, media segments,
trickplay endpoints, backups. Plan each as its own phase when reached.
- P19.1 Trickplay and chapter images (the former P16.11). Off by default
  per library, as in Jellyfin; frames decoded on the GPU path (foxden-gpu)
  where the host has it, ffmpeg otherwise.
  - P19.1a Trickplay storage and serving: `trickplay_infos` read and
    written (foxden-db), the folder layout (data folder or beside the media,
    `{width} - {TW}x{TH}/{i}.jpg`), `GET /Videos/{id}/Trickplay/{w}/tiles.m3u8`
    and `.../{index}.jpg`, the `Trickplay` DTO field and the master
    playlist's `#EXT-X-IMAGE-STREAM-INF` lines; the importer copies
    Jellyfin's tiles, so imported rows have files.
  - Generation is ours, not Jellyfin's pipeline (only what clients see
    must match: sheet layout, thumbnail times, playlists, DTOs). Jellyfin
    runs ffmpeg once per width over the whole file, writes every frame as
    a JPEG and decodes them again to tile. Here one pass per file: seek
    to the stored keyframe before each thumbnail time and decode only
    from there (or take the keyframe itself; measured), scale each frame
    to every configured width straight into its sheet cell, encode each
    sheet once; chapter image times are taken in the same pass. GPU
    decode and scaling (foxden-gpu, libplacebo stage) first, ffmpeg (one
    frame per seek) for the rest. Measured against Jellyfin's ffmpeg
    command on the test media.
  - P19.1b The frame pass (ADR 0062): a `FrameSampler` (foxden-media) that yields frames
    at requested times by seeking through the keyframe index, native demux
    plus GPU decode and scaling where supported, ffmpeg seeks otherwise;
    tile sheets built in memory (foxden-images: row-major cells, full-size
    sheets, JPEG quality, bandwidth as Jellyfin computes it); benchmarks.
  - P19.1c1 Trickplay generation: the generator (one pass for every
    missing width), the per-video refresh (which videos qualify, library
    switch, `regenerateTrickplay`, Jellyfin's existing-sheets import,
    pruning), the "Generate Trickplay Images" task, and generation during
    scans and refreshes (`ExtractTrickplayImagesDuringLibraryScan`) through
    a queue.
  - P19.1c2 Trickplay upkeep: sets cleared when the file changes or the
    item goes, and the "Migrate Trickplay Image Location" task for
    `SaveTrickplayWithMedia`.
  - P19.1d1 Chapter pictures stored and served: chapter image columns
    kept across re-probes, `ImagePath`/`ImageTag`/`ImageDateModified` in
    DTOs, `/Items/{id}/Images/Chapter/{index}`.
  - P19.1d2 Chapter picture extraction from keyframes (as ADR 0062):
    Jellyfin's eligibility and seek rules, existing files reused, dead
    ones deleted, the failures file, the "Extract Chapter Images" task and
    scan-time extraction; pruned with the trickplay data on a file change.
  - P19.1d3 Dummy chapters (`DummyChapterDuration`); the importer copies
    Jellyfin's chapter pictures.
- Plugins as separate processes (ADR 0061), in layers:
  - Events: a complete server event feed (item added or changed, playback
    started/progress/stopped, user data, users, tasks) over the WebSocket,
    plus optional signed outgoing webhooks; plugins act through the public
    API with an API key of their own.
  - Registration: a plugin registers its name, version and a settings
    schema; `/Plugins` and `/Packages` answer in Jellyfin's shape from
    those registrations (no package installs from repositories).
  - Generated settings pages: the dashboard renders each plugin's schema as
    a form and stores the values, which the plugin reads through the API.
  - No in-process plugins (no native libraries, no WASM runtime), no remote
    metadata providers (ADR 0060). Needs a plugin cannot meet this way
    become core features or API additions.
  Sub-steps (P19.2, the event types after Jellyfin's Webhook plugin's
  notification types so plugins written for it map over):
  - P19.2a Server events: a `ServerEvent` (typed, numbered, timestamped)
    published on one hub in `AppState` (a broadcast channel plus a ring
    of recent events) from the places that already see them: library
    changes (item added, updated, removed, per item, not batched),
    playback start/progress/stop, user data saved, users created,
    updated, deleted, password changed, locked out, sign-in success and
    failure, sessions started and ended, tasks completed. No consumer
    yet but tests.
  - P19.2b The event feed: `/foxden/Events`, a WebSocket for administrators
    (an API key or an admin token) streaming events as JSON
    (`{Sequence, Type, Date, Data}`), filtered by the types asked for,
    resuming after a sequence number while the ring still holds it (a
    gap marker otherwise). Jellyfin's own WebSocket is left unchanged.
    `docs/plugins.md` starts here.
  - P19.2c Webhooks: stored targets (URL, secret, event types,
    enabled), delivered as JSON POSTs signed with HMAC-SHA256 over the
    timestamp and body, retried with backoff from a bounded queue.
    - P19.2c1 Storage, delivery and `/foxden/Webhooks` for administrators
      (with a test delivery).
    - P19.2c2 A dashboard page for them.
  - P19.2d Plugin registration: a plugin registers itself with its API
    key (`/foxden/Plugins`: id, name, version, description, a settings
    schema, an image); Jellyfin's `/Plugins` endpoints answer from the
    registrations (list, enable/disable, uninstall forgets it,
    configuration read and written as the schema allows, image,
    manifest), and a settings change is an event.
  - P19.2e Packages and repositories: `/Packages` lists the registered
    plugins as packages, `/Repositories` is kept and returned, installs
    are refused (nothing installs from repositories here).
  - P19.2f Settings pages: our dashboard lists the plugins and renders
    each schema as a form (`ConfigForm`); `/web/ConfigurationPages` and
    `/web/ConfigurationPage` serve a generated page per plugin so
    jellyfin-web's dashboard shows them too.
    - P19.2f1 The generated pages for jellyfin-web.
    - P19.2f2 Our dashboard's plugin list and settings forms.
  - P19.2g A worked example: a small notification plugin in `examples/`
    using the feed, registration and settings, run by an integration
    test; `docs/plugins.md` completed.
- P19.3 LDAP and OIDC sign-in as built-in, optional features (Jellyfin
  needs plugins for them), off by default (ADR 0063): local accounts,
  including those imported from Jellyfin, stay the default and keep
  working alongside them.
  - P19.3a Providers: the table, `/foxden/AuthProviders` (secrets
    write-only), the identity table, `/Auth/Providers` listing them.
  - P19.3b LDAP sign-in through `AuthenticateByName`: search and bind,
    TLS, identity lookup, refusal when a local name is unlinked, tests
    against an in-process `ldap3_proto` server.
  - P19.3c Making users on first sign-in and the group rules (allowed,
    administrator), checked at each sign-in.
  - P19.3d Linking and unlinking by an administrator (API), refusing
    password changes and resets for linked users.
  - P19.3e Dashboard pages: providers (add, edit, test the connection)
    and a user's links.
  - P19.3f OIDC core: discovery, code flow with PKCE, ID token checks,
    claims, identity lookup and making users.
  - P19.3g OIDC in the web clients: our sign-in buttons and callback,
    the jellyfin-web credentials page, linking one's own account.
  - P19.3h `docs/sign-in.md`: setting up LDAP (OpenLDAP, Active
    Directory, LLDAP) and OIDC (Authentik, Keycloak, Authelia), Quick
    Connect for other apps.

### Phase 20: Extensions (ADR 0005, ADR 0006)
Each is opt-in, configurable, and tested to leave plain Jellyfin requests
unchanged. Order by measured benefit; plan each as sub-steps when reached.
- P20.1 Reverse-proxy guide (ADR 0006), each setup checked against a
  real proxy:
  - P20.1a nginx over the Unix socket (the recommended setup), with
    HTTP/3, TLS, compression, workers and system settings; nginx over
    TCP (`docs/reverse-proxy.md`).
  - P20.1b Traefik: dropped (user decision 2026-12-10). It cannot
    reach a Unix socket, its 60 s read timeout cuts slow uploads, and
    its WebSocket works over HTTP/1.1 only; nginx covers the need.
  - P20.1c The PostgreSQL side (`docs/postgresql.md`): host and
    container setups, tuning, backups/restore and major-version
    upgrades; `/health` follows the database, as Jellyfin's does.
- P20.2 Caching. Already there: immutable web assets and page ETags
  (P15.6c), `Last-Modified` with 304 on files (P8). Added: a weak
  `ETag` on images with `If-None-Match` → 304 (Jellyfin's own
  `If-Modified-Since` case is kept). HLS segments are not cached:
  players do not fetch one twice.
- P20.3 Response compression: done in P15.6c (level 5 since P20.1).
- P20.4 Keyframe index per file: done in P11.1 (stored at scan time;
  copied video is cut on real keyframes).
- P20.5 Segment reuse: dropped (user decision 2026-12-10). Remuxed
  segments cost about as much to cut again as to read back, GPU segments
  are made independently and cheaply on a seek, ffmpeg runs restart on
  seeks and adapt their preset (their segments cannot be mixed), and a
  second viewer with the exact same profile is rare for gigabytes of
  disk per title.
- P20.6 Dropped (user decision 2026-12-11): every client that plays
  DASH also plays HLS, which already serves fMP4 segments.
- P20.7 Postponed (user decision 2026-12-11) until a client of ours
  polls full lists: `/foxden/Sync`, changes since a cursor (items, user
  data).
- P20.8 `docs/foxden-openapi.json` generated from the `/foxden/` route tables
  (to build after P20.9, user decision 2026-12-11). Done: `FoxdenDoc` rows
  beside the route rows, schemas from the types (`schemars`).
- P20.9 Remote channels (ADR 0010): a library of the user's YouTube and
  Twitch subscriptions through rustpiped (its API guide, 2026-12-10:
  keys, subscriptions, feed, live list, detail, HLS and history are
  available; parts A–D are announced in `/config` `extensions`).
  - P20.9a foxden-providers `RustpipedClient`: `/config`, `/x/subscriptions`,
    `/x/feed` paging, `/x/live`, `/x/streams`, errors (401, 429 with
    `Retry-After`, 5xx), against a fake rustpiped in tests.
  - P20.9b Linking: the rustpiped address (server setting), a per-user
    API key checked against `/x/subscriptions`, a settings page, and a
    per-user TV-shows library only that user can open.
  - P20.9c Sync (scheduled task): channels as series (name, avatar,
    banner, description), items as episodes in a season per year,
    dated by `uploaded` (YouTube) or `startedMs` (Twitch); the stored cursor; subscription changes;
    Shorts, upcoming and members-only hidden by default (per library).
    Done without the per-library switches, which wait for a user to
    want Shorts or upcoming videos shown (P20.9c2, on demand).
  - P20.9d Playback: an HTTP media source built at play time
    (`/x/hls/{id}.m3u8`, `maxHeight` from the user's limits), direct
    play for clients that take HLS, ffmpeg from the URL otherwise;
    rustpiped's error message shown on failure. Done; the message
    goes to the log, as `PlaybackInfo` only carries an error code.
  - P20.9e Detail: description, chapters and WebVTT subtitles from
    `/x/streams` when an item is opened. Done (no burn-in of these
    subtitles).
  - P20.9f Live: Twitch (and later YouTube) broadcasts while live, the
    live list every 2 minutes, finished broadcasts. Done for Twitch;
    finished broadcasts are removed until rustpiped's VODs ship (P20.9h),
    YouTube live waits for its part D.
  - P20.9g Optional per-user watch-state sync with `/x/history`
    (wanted, user decision 2026-12-11: positions follow the user
    between devices and rustpiped's own players). Done.
  - P20.9h The planned parts as rustpiped ships them: flags (A,
    age-restricted as a parental rating), channel art (B), Twitch
    artwork, VODs and the batch lookup (C), YouTube live (D). All four
    shipped 2026-12-11. User decision 2026-12-11: a channel's older
    saved Twitch broadcasts are fetched on its first sync for the same
    recent window as YouTube videos
    (`/x/channels/twitch/{login}/videos`). rustpiped's OpenAPI document
    is `spec/rustpiped-openapi-2026-12-11.json`; its routes for these
    parts are `/x/feed/items`, `/x/streams/twitch/vod/{vodId}`,
    `/x/hls/twitch/vod/{vodId}.m3u8` and the channel videos above.
    Done: A (rated `18`, rechecked through the batch lookup,
    `NotAllowed` on refusal), B (already taken at P20.9c), C (VOD
    episodes, ended broadcasts settled through the lookup, older VODs
    read once per channel) and D (YouTube streams as their videos'
    episodes, endless until the recording).
- P20.10 The 16 Library operations no phase covered (theme media,
  counts, ancestors, media folders and paths, available options, update
  reports from Sonarr and Radarr, deletion). Done.

### Phase 21: SyncPlay
User decision 2026-12-11: wanted, and a major feature: Jellyfin's
SyncPlay is unreliable, so the aim is a sturdier one on the same wire
protocol (the `SyncPlay` and `TimeSync` endpoints, the WebSocket
messages clients expect). Research (2026-12-11): Jellyfin's group waits without limit while any
member buffers (no timeout; members leave only when their session
ends), a tick/millisecond mix-up removes the recovery margin, one fixed
500 ms tolerance makes slow links loop on corrections, commands reach
one socket per session, and late joiners start at the wrong position.
The Android app, Jellyfin Desktop, webOS and Tizen show the server's web
client, so ours needs SyncPlay for them to have it.

Design (user decision 2026-12-11): the group keeps playing on its own
clock; a member who stalls, lags or drops out catches up alone and
nobody else waits. After a short grace (2-3 s) the others go on; when
the member is ready the server sends it alone a seek to where the group
will be once it has loaded (aiming ahead by that member's learned load
time); a member that keeps missing is left unsynced for a while and
tried again later. Deliberate pause, seek and play still apply to the
whole group. A new item's first start waits for everyone, at most
10-15 s. A server setting offers Jellyfin's "wait for everyone" instead.
- P21.1 Server: groups, members, the play queue, the group states, the
  22 SyncPlay endpoints, `GetUtcTime`, the WebSocket messages, in
  Jellyfin's wire format, with the design above; per-member tolerances
  from measured delay, corrections rate-limited, every socket of a
  session told, a disconnect grace (about 60 s) before a member is
  removed, empty groups deleted, a join snapshot stamped at sending.
  Done: `foxden-sync-play` (L1) and foxden-api's routes.
- P21.2 Tests with fake clients over WebSocket, and the conformance kit
  of the syncplayv2 plugin project. Done: foxden-server's `sync_play` test
  over real sockets. The kit (kontell/syncplay-conformance) was read and
  not run: it tests that project's protocol v2 extension (snapshots,
  member lists, beacons, `Hello`), which no stock client speaks, and
  expects a stalled member to pause the group; its other ideas are in
  our tests.
- P21.3 Web client: create, join, leave; the player reports buffering
  and readiness and follows timed commands on the server's clock.
  - P21.3a The core without a browser: the server's clock estimated
    from `GetUtcTime` (the sample with the shortest round trip of the
    last eight), the group messages read, and a follower turning each
    command into player actions (seek, play at a local time, pause,
    stop) as jellyfin-web does, ignoring commands from before joining
    or for another entry; the Ready and Buffering reports.
  - P21.3b The socket and the groups: a "Watch together" page (groups
    the user may join, create, join, leave) and a SyncPlay island in
    the shell on every page while the browser is in a group (a cookie,
    as the music bar), holding the WebSocket across page swaps, showing
    the group and its members, and opening each new queue entry's page;
    "Watch together" on items (the item, a season's or series' episodes,
    an album). The server answers a join from a session without a socket
    as a reconnect when its first socket opens.
    Done differently (ADR 0065): the island joins once its socket is
    open, and a join from a member already in the group restores it
    quietly. "Watch together" covers videos, seasons and series; albums
    stay with the music player.
  - P21.3c The player in a group: play, pause and seek go to the group,
    commands drive the media element, buffering and readiness are
    reported, the end of an entry asks for the next. Done, with speed
    correction of small drift (ADR 0065), checked in two headless
    browsers.
- P21.4 Jellyfin Desktop: the same through its mpv player (wanted, user
  decision 2026-12-11). Done for video and music (ADR 0065), tested
  with an emulated mpv; to be tried in the real app.
- P21.5 Guest links (user decision 2026-12-11): a user with SyncPlay
  create permission makes a link to their group; anyone with it joins
  from a browser under a display name, without an account, and reaches
  only that group's queue (items, pictures, subtitles, streams) and its
  playback, through separate guest endpoints that check every item
  against the queue; nothing else accepts a guest code. Guests' streams
  use the creator's limits. Chosen when making the link: whether guests
  control playback or only watch, how many may join (10 by default,
  unlimited allowed), and the longest it lasts (24 hours by default);
  it also ends when everyone has left, or when its creator revokes it.
  Browsers only (the apps need a sign-in). After P21.3.
  Done differently (user decision 2026-12-12, ADR 0066): no separate
  endpoints; a guest token acts as the creator on the existing routes
  behind one gate that refuses everything but the queue's items, the
  group's SyncPlay and the socket. Control lets guests pause, seek and
  move through the queue, never add to it.
  - P21.5a Server: links and passes (`foxden_sync_play::GuestLinks`), the
    guest token, the gate, guest members and sessions,
    `/foxden/SyncPlay/GuestLinks`. Done.
  - P21.5b Web client: making, copying and revoking links on the
    SyncPlay page; the guest's page (a name, then a player following
    the group, video or music); a two-browser check. Done.

- P21.6 Listening together (user decision 2026-12-11, before P21.4):
  "Listen together" on songs, albums, playlists and artists makes the
  group's queue the music; the music bar follows the group (no page per
  track), its controls (play, pause, seek, next, previous, shuffle,
  repeat, play next, add to queue) act for the group, crossfade is off
  in a group (gapless stays).
  Done (ADR 0065), with one change: in a group a track change waits for
  everyone to be ready (about a second), so it is not gapless. Playlists
  wait for a music "Play" on their pages.

### Phase 22: Lyrics
User decision 2026-12-11: wanted, low priority, after everything else
planned. The 6 `Lyrics` operations (get, upload, delete, search and
download through lyrics providers), from the sidecar `.lrc`/`.txt`
files and the embedded tags the scanner already reads (P3), and synced
lyrics in foxden-web's music player.
Jellyfin 10.11 ships no lyrics provider (plugins such as LRCLIB add
them): its remote search answers an empty list.
- P22a (done). Scan: a track's first lyrics file (`.lrc`, `.elrc`, `.txt`
  named after it, in its folder or metadata folder) is its `Lyric`
  stream, after the file's own; without one, the lyrics of its tags are
  written to `<name>.lrc` in its metadata folder (never the media
  folder, ADR 0023) and become it. `HasLyrics` on every track, read
  from the stored streams. Tracks probed before are probed once more.
- P22b (done). LRC and plain-text parsing (`LyricDto`: lines, word cues of
  enhanced LRC) and `GET /Audio/{itemId}/Lyrics`.
- P22c (done). Upload and delete (`LyricManagement`).
- P22d. Remote lyrics. User decision 2026-12-14: LRCLIB built in,
  opt-in per music library (ADR 0067).
  - P22d1 (done). The LRCLIB client, the opt-in library option (with
    foxden-web's library page), search, preview and download.
  - P22d2 (done). The "Download missing lyrics" task (`DownloadLyrics`, daily)
    over enabled libraries, by exact match, not asking again for a
    track LRCLIB lacked for a while.
- P22e (done). foxden-web: the lyrics view beside the music player, following
  the playing line of synced lyrics.

### Phase 23: Parity gaps
User decision 2026-12-14: after Phase 22, an audit compared Jellyfin
10.11.11's server behaviour and jellyfin-web with ours (the API itself
has 387 of 388 operations). The gaps below are built in this order;
what ADRs 0006, 0017, 0030, 0060 and 0061 and DLNA leave out stays out.
Books and photos are dropped as library types (ADR 0068), with empty
answers for clients.
- P23.1 Settings that do nothing today.
  - P23.1a (done). `AllowHevcEncoding` and `AllowAv1Encoding` reach the
    encoders (`AppState::encoder_options` left both off whatever the
    administrator chose), with foxden-web's checkboxes; the master playlist
    entries that waited on the transcoder: SDR fallbacks of copied HDR
    video and adaptive bit rates.
  - P23.1b (done). The item filters that have data now: `hasSubtitles`,
    `isHd`, `is4K`, `minWidth`/`maxWidth`/`minHeight`/`maxHeight`,
    `videoTypes`, `isPlaceHolder` (always false here), `adjacentTo`;
    docs/wire-format.md's "Accepted but not applied" list brought up to
    date (`collapseBoxSetItems` is applied).
  - P23.1c The library and server options stored but never read.
    - P23.1c1 (done). `AllowEmbeddedSubtitles`, `ChapterImageResolution`,
      `EnableSlowResponseWarning`/`SlowResponseThresholdMs` (with
      `X-Response-Time-ms`); `DisabledLocalMetadataReaders` stays
      unread, as in Jellyfin.
    - P23.1c2 (done). Embedded video metadata (`FetchEmbeddedInfo`:
      title, sort name, overview, genres, studios, rating, dates, season
      and episode numbers, people from the container's tags) filling
      what no NFO gave, with `EnableEmbeddedTitles`,
      `EnableEmbeddedExtrasTitles` and `EnableEmbeddedEpisodeInfos`,
      offered with `AllowEmbeddedSubtitles` on foxden-web's library page.
- P23.2 (done) Books and photos dropped (ADR 0068): foxden-web stops offering
  books libraries and labels home video libraries "Videos"; a books
  library made elsewhere stays, empty, with a note on the libraries
  page; `Book`, `AudioBook`, `Photo` and `PhotoAlbum` queries answer
  empty lists (tested); the importer leaves those items out.
- P23.3 The library types not scanned yet.
  - P23.3a (done) Music videos: one `MusicVideo` per video, from its NFO
    (`<musicvideo>`: artist, album, year) or the file name; linked to
    artists by name as Jellyfin does.
  - P23.3b (done) Home videos: every video a `Video` item, folders as browsable
    `Folder` items; photos are not scanned.
  - P23.3c (done) Mixed movies and shows: each folder resolved as a series
    (`tvshow.nfo` or season folders) or a movie, through the existing
    resolvers.
  - P23.3d (dropped, user decision 2026-12-15) foxden-web: the views for
    these libraries (music videos by artist, home video folders).
    jellyfin-web's stable layout shows music video, home
    video and mixed libraries as plain folder lists, which foxden-web's
    library page already does (folders open as folders, videos their
    details); grouping music videos by artist goes beyond it.
- P23.4 Server features.
  - P23.4a (done) Automatic collections: movies sharing an NFO `<set>` gathered
    into a box set after scans, in libraries with
    `AutomaticallyAddToCollection`.
  - P23.4b (done) Client auto-discovery: UDP 7359, answering "who is
    JellyfinServer?" as Jellyfin does, while `AutoDiscovery` is on; the
    address it gives follows the published URI (ADR 0006).
  - P23.4c (done) Images from children: an album's primary from a track's
    embedded cover, folders' from a child.
  - P23.4d (done) Collages for collections, playlists, genres and
    library tiles without art, remade when their contents change.
    Reshaped (user decision 2026-12-15): Jellyfin gives a locked
    collection its first member's image (no collage), playlists and
    genres square collages of up to four pictures, and library tiles a
    960x540 strip with the library's name drawn on it (Skia text with
    font fallback); the first two are made, the library tiles dropped
    (font rendering for a picture foxden-web and clients already caption).
  - P23.4e (done) A frame as the primary image of videos with none (episodes,
    home videos), from the frame pass (ADR 0062).
  - P23.4f (done) Playlist files (`.m3u`, `.m3u8`) in music libraries as
    playlists, read-only, entries matched by path.
- P23.5 foxden-web: the editors the server already backs.
  - P23.5a Metadata editor, split:
    - P23.5a1 (done) The fields (genres, studios, tags, dates,
      ratings, numbers, display order), locks and external ids.
    - P23.5a2 (done) People: add, edit and remove credits (no
      reordering, as in jellyfin-web).
  - P23.5b (done) Image editor: list, upload, delete, backdrop order
    (no remote image search: the server has no image providers).
  - P23.5c (done) Subtitles: upload and delete (no search: no provider).
  - P23.5d (done) Lyrics editor: upload, delete, and LRCLIB search, preview
    and download where the library enabled it (ADR 0067).
  - P23.5e Collections and playlists, split:
    - P23.5e1 (done) "Add to playlist" and "Add to collection" pages
      (an existing one or a new one); P23.5f's item menu and
      selection link them.
    - P23.5e2 (done) A playlist's page with its entries: remove, reorder;
      removing from a collection on its page.
    - P23.5e3 (done) Save the music queue as a playlist.
  - P23.R Rename to Foxden (user decision 2026-12-15, ADR 0069), done
    before the rest of Phase 23:
    - P23.R1 (done) The names users and machines see: the program and its
      commands, the data folder, our `JF_*` environment variables, the
      web client's name and labels, user agents, stored task keys, the
      docs.
    - P23.R2 (done) The crates `jf-*` become `foxden-*` (and `jf_` names in
      cookies, browser storage and test databases).
    - P23.R3 (done) Our `/rs/` routes move to `/foxden/`, with the `Rs` names
      in code, strings and `docs/foxden-openapi.json`.
    - P23.R4 (done) The "Ember" default theme and placeholder logo and
      favicon; `docs/branding.md` lists the assets to design.
  - P23.5f The item menu and multi-select, split:
    - P23.5f1 (done) The item page's "⋯" menu (add to collection or
      playlist, download, copy stream URL, delete, the image, subtitle
      and lyrics editors, refresh metadata; the music and SyncPlay
      queue entries move into it) and the pages it leads to
      (`/web/delete`, `/web/refresh`, `/web/item/{id}/download`).
    - P23.5f2 (done) The cards' menu and the selection bar offer the
      same (add to collection or playlist, delete, refresh; download on
      cards).
  - P23.5g The user's own profile and the forgot password pages, split:
    - P23.5g1 (done) The Profile settings tab: the user's image (upload,
      delete; shown in the top bar) and password.
    - P23.5g2 (done) The forgot password pages: a PIN file for the user
      name, then the PIN.
- P23.6 (done) foxden-web player: trickplay thumbnails on the seek bar;
  picture-in-picture.
- P23.7 Remote control.
  - P23.7a (done) foxden-web as a controllable session: capabilities
    (`SupportsMediaControl`, playable types, commands) and the
    `Play`, `Playstate` and `GeneralCommand` messages in the video and
    music players.
  - P23.7b foxden-web controlling another session, split:
    - P23.7b1 (done) The dashboard's session cards: what plays, where
      and how (play method, transcode reasons), play/pause, stop and a
      message.
    - P23.7b2 and P23.7b3 (dropped for now, user decision 2026-12-16; a
      later option): a "play on" choice sending `Play` to another
      session, and a remote control panel for it. Jellyfin's apps cast
      with their own embedded jellyfin-web, so these would serve only a
      desktop browser driving a TV; the dashboard cards cover pause,
      stop and messages.
- P23.8 Smaller gaps, chosen by the user (2026-12-16); each is still
  questioned before it is built. Dropped: Prometheus `/metrics`, person
  images from `metadata/People` (nothing writes there without remote
  providers), the Upcoming tab (future episodes come from providers),
  local trailers, the controls settings page.
  - P23.8a (done) User data cleanup: removing an item's last use of a
    user data key dates the data; `CleanupUserDataTask` deletes it after
    90 days (daily, where Jellyfin has no trigger).
  - P23.8b (done) The Folders view (`EnableFolderView`).
  - P23.8c (done) The audio normalization scan (EBU R128, `EnableLUFSScan`).
  - P23.8d (done) foxden-web: the library filter dialog (genres, years,
    ratings, tags, HD/4K, features, series status).
  - P23.8e (done) foxden-web: the Suggestions and Episodes tabs.
  - P23.8f (done) foxden-web: the Networks tab and the music Artists and
    Playlists tabs.
  - P23.8g (done) foxden-web: media info and scenes on item pages.
  - P23.8h (done) foxden-web: theme songs and videos (opt-in).
  - P23.8i (done) foxden-web: the screensaver.
  - P23.8j1 (done) foxden-web: the rest of the display and home
    settings our client acts on (page size, banner, Next Up, missing
    episodes, the libraries' order and places, watched items in Latest).
  - P23.8j2a (done) foxden-web: audio normalization in the music
    player (track or album gain), the allowed audio channels and the
    largest transcoding resolution. Left out: DTS and TrueHD (browsers
    decode neither), Chromecast, external players, cinema mode, the
    display mode and the TV home layout (nothing to act on in a
    browser, or dropped features).
  - P23.8j2b (done) foxden-web: subtitle appearance (font, weight,
    colours, shadow, position) for the text subtitles our player draws.
  - P23.8k (done) foxden-web: branding (custom CSS, login disclaimer)
    and its dashboard page.
  - P23.8l (done) foxden-web: the dashboard's library display and
    trickplay pages, with the settings the server acts on. Left out:
    the NFO page (we write no NFO files, ADR 0018), the date added
    choice (scans take the file's write time) and the trickplay
    settings our native generator has no use for.
  - P23.8m (done) foxden-web: the user policy fields left out
    (deletion, SyncPlay, access schedules, image). The sign-in provider
    is the Sign-in tab's (ADR 0063); the password reset provider, of
    which there is one, is not offered (jellyfin-web hides it then).
  - P23.8n (done) Per-library audio and subtitle defaults (user decision
    2026-12-16; our own, Jellyfin has only per-user ones): per user and
    library, an audio language, a subtitle language and a subtitle mode,
    each set or "as my settings"; the server's default track choice
    (`media_batch`) takes them before the user's settings, so every
    client gets them through `DefaultAudioStreamIndex` and
    `DefaultSubtitleStreamIndex`; remembered selections still win. Set
    on foxden-web's playback and subtitle settings pages (a section per
    library), stored in a table of their own.
  - P23.8o (done) foxden-web: a missing episode warning (user request
    2026-12-16; our own, Jellyfin goes on silently). When the episode
    the player would play next does not follow the one playing (in the
    same season, its number is not one past the current episode's last;
    in the next season, it is not that season's first; specials and
    unnumbered episodes are not checked), the "Up next" card names the
    episode that seems to be missing and does not play on by itself;
    the user chooses to go on. Built where the next episode is picked
    (`playback_target`), from the numbers the server already sends.
  - P23.8p (done) A parametric equalizer (user requests 2026-12-16; our own).
    Profiles kept per user on the server (headphones move between
    devices; a first-party phone app will read them too): a table and
    `/foxden/equalizer` routes with typed filters, in
    `docs/foxden-openapi.json`. Which one is active (or none) is kept
    per device. Imported from AutoEQ's `ParametricEq.txt` (EqualizerAPO's
    format: `Preamp`, then `PK`, `LSC`/`HSC`, `LS`/`HS`, `LP`/`HP`
    filters with Fc, Gain and Q; `OFF` lines skipped) by pasting or
    choosing the file. Each filter an
    `IIRFilterNode` with the RBJ cookbook's coefficients at the audio
    context's rate (the built-in shelves ignore Q, unlike EasyEffects
    and EqualizerAPO), after the normalization gain and the preamp, in
    the music player (P23.8j2's Web Audio chain) and the video player.
    The desktop app's mpv, through its own filters, later.
    Built in two: P23.8p1 (done) the server (foxden-core's
    `EqualizerSettings` and its AutoEQ reader, the table, the routes);
    P23.8p2 (done) foxden-web (a settings page, both players' audio
    chains).
  - P23.8q (done) Disc folders for badly tagged albums (user decision
    2026-12-16; our own, beyond Jellyfin; the API's shape unchanged).
    Unmanaged rips often tag each disc as an album of its own: tracks
    in `Disc 1`/`Disc 2` (or `CD N`, `Disk N`) folders of one album all
    say disc 1, or none, and their album tags differ only by a "(Disc
    N)", "[CD N]" or "- Disc N" suffix, so the album takes one disc's
    name and the discs' tracks interleave. Only where the tags
    contradict the folders: a track's disc number comes from its
    folder when the album's tags do not tell the folders apart, and the
    album's name drops such a suffix when its tracks' album tags differ
    only by it. Well tagged albums are untouched. A server-wide switch,
    on by default, in our own settings (a `/foxden/` route, in
    `docs/foxden-openapi.json`), on the dashboard's library display
    page; changing it takes effect at the next scan of the albums. Test
    with an unmanaged collection having such a release.

### Phase 24: Large libraries (user request 2026-12-17)
The scan benchmark (5000 tiny files) and the query plan review (P8.x2)
stop at a small library; every query was a few milliseconds there, and
candidates were left for "a much larger library". This phase measures
a large one end to end, then fixes what the numbers show. Rules: each
fix is a sub-step with before and after numbers in
`docs/performance.md`; nothing a client sees changes.
- P24.1 (done) Measurement harness: `scripts/measure-large-library.py` writes a
  synthetic media tree of a chosen size (default about 100k items:
  10k movies with NFOs carrying genres, a studio and ten actors from a
  pool of 20k people; 400 series of 5 seasons of 24 episodes with
  series NFOs and casts; 1500 artists of 2 albums of 12 tracks), runs a
  release server on a fresh database, adds the libraries, and records:
  the first scan's time and the server's peak memory, user data for
  several users written directly (played, positions, favourites), the
  times (median and 95th percentile of repeated runs) of the requests
  jellyfin-web and foxden-web make (home sections, library pages at
  the first and a deep page under each sort, filters, search, latest,
  resume, next up, a series, a season, an album, an artist, a person,
  genres and studios lists) and of foxden-web's pages, and an unchanged
  rescan. Results go to `docs/performance.md`.
- P24.2 Fixes, one sub-step each, in the order of the measured cost
  (lettered as they are found). The harness's `--reuse` times the
  requests again on the last run's library.
  - P24.2a (done) Next Up: outlines, batches, generic plans.
  - P24.2b (done) Library filters by `top_parent_id`.
  - P24.2c (done) By-name lists check each name's use, stopping at
    the first.
  - P24.2d (done) Latest groups outlines.
  - P24.2e (done) foxden-web's library and item pages fetch together.
  - P24.2f (done) Libraries scanned at once no longer deadlock on
    shared values.
- P24.3 (done) Measure again with the harness, record it, and check in
  with the user. The rescan's peak memory (1.3 GB at 120k items) stays
  as it is (user decision 2026-12-17). Phase 24 is done.

### Phase 25: Resource use (user request 2026-12-17)
Numbers for what the server typically uses: memory and CPU at idle,
while people play directly, and while it transcodes. Not a hunt for
fixes; a fix follows only where a number stands out.
- P25.1 (done) Harness: `scripts/measure-resources.py` runs a release server
  on a real media folder given to it (read only; its own database and
  data folder), samples the server and its child processes every
  second (resident and proportional memory, CPU) and the GPU's busy
  share, and plays like clients do (PlaybackInfo, playback reports,
  direct streams read at their bit rate, HLS segments fetched 30
  seconds ahead). Scenarios: idle after start and after the scan;
  direct play of one and four videos and of four music tracks;
  transcodes to 720p of one and three videos on the GPU path and on
  ffmpeg (the GPU hidden from the server); four music transcodes. Also
  idle on the Phase 24 library (120k items) after start, after
  browsing and after a rescan. Results go to `docs/performance.md`.
- P25.2 (done) Look at the numbers with the user: no fix. The memory
  the server keeps after its peaks stays (user decision 2026-12-17: the
  system takes it back under pressure); no allocator change. Phase 25
  is done.

### Phase 26: Unix integration (user request 2026-12-17)
Foxden is a Linux server first (Windows stays unsupported for running a
server: no changes made for it). This phase audits where the kernel and
systemd offer something better than the portable path, measures it,
and builds what pays off; the user picks from the audit.
- P26.1 (done) Streamed files are read 256 KiB at a time instead of
  `ReaderStream`'s 4 KiB, each read a trip to tokio's blocking pool:
  direct play went from 216 MB/s at 9 CPU seconds a GB to 2.9 GB/s at
  0.5 (`file_response::body_from_reader`; also attachments, logs and
  progressive transcodes).
- The audit (2026-12-17) also judged two things not worth building:
  io_uring (tokio's is behind `tokio_unstable`, many hosts switch it
  off with `kernel.io_uring_disabled` or seccomp, and what file serving
  still costs is the kernel's copies, which it keeps; a rescan is 78%
  user time) and handing direct play to nginx (`X-Accel-Redirect`,
  saving one copy now cheap). The user chose P26.2-P26.6.
- P26.2 (done) Background work at low priority: a new L1 crate
  `foxden-os` (Linux facilities, no-ops elsewhere) has a second tokio
  runtime whose threads run at nice 19 (which also puts their disk
  reads at the lowest best-effort I/O priority). Library scans,
  scheduled tasks and the picture queue run on it, with a database
  pool of their own; their blocking work (probes, pictures, loudness,
  intro comparison) and the ffmpeg they start are lowered too.
  Playback, transcodes and requests keep normal priority.
- P26.3 (done) systemd: readiness and watchdog through `NOTIFY_SOCKET`
  (`Type=notify`, `WatchdogSec`, the unit in docs/reverse-proxy.md
  updated), and console logs without colour codes when they do not go
  to a terminal (journald, files).
- P26.4 (done) Landlock for ffmpeg: each ffmpeg the server starts may read
  only the media, the server's own folders and system libraries, and
  write only its output folder (kernel 5.13+; skipped where the
  kernel lacks it).
- P26.5 (done) Readahead hints: streamed files are opened with
  `POSIX_FADV_SEQUENTIAL` (a doubled readahead window, for spinning
  disks). Not probes: they jump between headers and index.
- P26.6 (done) `TCP_NODELAY` on the TCP listener's connections
  (`NoDelayListener`). Phase 26 is done.

### Phase 27: Build optimisation (user request 2026-12-17)
Whether link-time optimisation and profile-guided optimisation make the
release build measurably faster where our own code is the cost (scans,
request handling, native media code). Direct play, GPU work and ffmpeg
gain nothing from them.
- P27.1 (done) Measure the release build as it is, with fat LTO and one
  codegen unit, and with PGO on top (trained on the Phase 24 library
  and the Phase 25 harness on real media): scan and rescan time and
  server CPU, request times, a music transcode's CPU, build time.
  `scripts/measure-large-library.py` gains repeated rescans and the
  server's CPU per part.
- P27.2 (done) Adopt LTO in the release profile if it pays. PGO only if it
  adds a clear margin over LTO alone, since every release then needs a
  training run; the user decides. User decision 2026-12-17: fat LTO and
  one codegen unit in `[profile.release]`; no PGO (about 7 more points
  of scan CPU, nothing for requests or streaming). Phase 27 is done.

### Phase 28: Subtitle extraction off the scan (user decision 2026-12-17)
Phase 27's measurements found that a first scan reads every Matroska
file in full: ADR 0021's scan-time extraction of embedded text
subtitles walks every block header, and those lie close enough that
the disk reads everything (146 GB at about 500 MB/s; a probe alone
reads about 1% of a file). On spinning disks a first scan of a large
library would take hours.
- P28.1 (done) Extraction leaves the scan: the scan only probes; a
  low-priority background job afterwards extracts the text tracks of
  files whose cache is missing or stale (new and changed files), and
  playback still starts an extraction on demand when one is not done
  (ADR 0021's PlaybackInfo path). ADR 0021 amended.
- P28.2 (done) Where a file's `Cues` index every block of a text subtitle
  track (mkvmerge writes such entries), extraction reads only those
  blocks (`CueRelativePosition`); otherwise it walks the file as now.
  Measure the bytes read on real files. Done for files mkvmerge wrote
  (others may cue only some blocks); see ADR 0021's notes.

### Phase 29: Read-only server (user discussion 2026-12-17)
The whole server under Landlock, as ffmpeg is (P26.4), so no bug or
exploited parser can change the media: the ruleset handles only the
write rights (write, truncate, create, remove, rename, link), so reads
stay open (libraries added later need nothing) and writes are allowed
only in the server's own folders (data, cache, logs, configuration,
transcodes, the socket's folder, the temporary folder) and `/dev`.
Applied at the top of `main`, before any thread starts (a ruleset only
tightens; a changed transcode or cache folder needs a restart, as most
path changes do). `FOXDEN_SANDBOX=off` turns it off.
- Item deletion from disk is refused softly while the lock is on:
  `CanDelete` is false for media items for every user, so clients hide
  "Delete", and a `DELETE /Items` answers Jellyfin's 401 as for a user
  without deletion rights; collections and playlists (in the data
  folder) stay deletable; foxden-web's user page greys out "Allow media
  deletion" with a note. Deleting happens in the *arr manager; the
  watcher then drops the item.
- The execute right too (user decision 2026-12-17): the server may
  start only ffmpeg (its folder) and system programs.
- Order: after Phase 28 (user decision 2026-12-17: build it).
- P29.1 (done) All of the above, ADR 0070.

### Phase 30: Public face (user request 2026-12-17)
After Phase 29, the GitHub repository is made ready for others.
- P30.1 (done) A README: Foxden as an API-compatible rewrite of Jellyfin
  10.11.11 in Rust (existing clients work); what it adds; what is
  notably different (nginx in front is expected, an *arr manager owns
  the media, PostgreSQL, Linux first with Landlock and systemd);
  installing; basic configuration.
- P30.2 (done) The release build (fat LTO) published as an alpha 0.1 GitHub
  release with the web client files.
- P30.3 Portable release builds (user discussion 2026-12-17): built
  in a container of an older distribution (a lower glibc), with
  libplacebo, shaderc, glslang, SPIRV-Tools, lcms2 and libdovi built
  from pinned sources and linked statically, so only glibc, the C++
  runtime and the Vulkan loader come from the host; a script packs the
  server and web client; an OCI image from the same recipe. Alpha 0.1
  goes out before this, built on the current rolling distribution.

## 6. Estimates (for scheduling only)
Server: about 258K lines of non-test C# in 10.11.11; the web client is about
120K lines of JS/TS. Expect around 100 sessions to M4 and around 300–500 for
full parity. Re-estimate after Phase 2 from the measured lines per session.
