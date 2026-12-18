# HISTORY

One "as built" entry per finished sub-step, added in the same commit as the
work. Append only; search it (`grep -n`) rather than reading it whole. No
commit hashes here; `git log --oneline` has them.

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

## P1.4a onwards (moved from PROGRESS.md's Done list)
- P1.4a: object-schema generator core (xtask/src/gen_model/{naming,objects}.rs);
  structs derive Debug/Clone/Default/PartialEq/Serialize/Deserialize +
  #[serde(default)], explicit #[serde(rename)] per field, snake_case names
  (keyword → r#type), nullable → Option + skip_serializing_if.
- P1.4b: all 261 object structs generated (objects.rs). The 4 oneOf schemas
  (GroupUpdate, InboundWebSocketMessage, OutboundWebSocketMessage,
  WebSocketMessage) are `pub type X = serde_json::Value` placeholders.
  Fields whose direct ref ($ref / single allOf) closes a cycle are boxed
  (Tarjan SCC in xtask/src/gen_model/graph.rs): BaseItemDto.CurrentProgram,
  RemoteSearchResult.AlbumArtist. An `enum` list next to `type`/`$ref`/
  `allOf` is ignored (TranscodingInfo.TranscodeReasons = Vec<TranscodeReason>);
  an untyped inline enum is a generator error. gen-model pipes its output
  through `rustfmt --edition 2024`, so generated files are fmt-clean (the
  old rustfmt.toml `exclude` was a no-op on stable and is gone). Unused
  workspace deps sqlx/tokio-util removed (re-add in Phases 3/4). 35 tests.
- Style kit: STYLE.md + AGENTS.md added, its lints merged into
  `[workspace.lints]` (expect_used no longer denied; `expect("why")` is the
  rule), catch_unwind disallowed in clippy.toml. Existing code conformed:
  JfGuid/JfDateTime parse only via FromStr (+ from_uuid/from_datetime),
  files manual/jf_guid.rs + jf_date_time.rs; gen_model/mod.rs only declares
  (implementation in command.rs, `Mode` enum instead of a bool); named
  structs instead of tuples (layers, Tarjan frames, enum variants);
  generated objects.rs imports enums by bare name. 36 tests.
- P1.5: the 4 oneOf schemas are enums (xtask gen_model/one_of.rs):
  discriminated by `Type`/`MessageType` via `manual/tagged.rs` (tag name
  and value case-insensitive), `WebSocketMessage` first-match (KeepAlive →
  inbound). Spec property defaults → generated `impl Default` (45 structs;
  variant structs carry their own tag). Nullable value types read "" as None
  (`manual/nullable.rs::empty_as_none`); `Guid?` rejects "" and writes NIL as
  null. `MediaStreamProtocol` reads null/"" as `http` (string_enum!
  `null_or_empty` form). Fixed: JfDateTime default was chrono MIN, now
  0001-01-01. Generator split into schemas/imports/struct_renderer/one_of.
  jf-model tests split into src/tests/. 47 tests.
- P1.6: `jf_api::QueryParams` (axum extractor, infallible): case-insensitive
  keys; `optional`/`optional_bool` (blank → None, bad → QueryError),
  `optional_enum` (bad → None), `comma_list`/`pipe_list` (repeated key not
  split, unparsable items dropped), `legacy_date_time`. Rules and known
  differences in docs/wire-format.md "Query strings". 56 tests.
- P1.7: `jf_model::lenient` (`Lenient` serde Deserializer over
  serde_json::Value: struct keys matched case-insensitively via serde's
  `fields`, last duplicate wins; numbers from plain number strings; scalars
  into strings; null → empty for non-Option Vec/map/struct/String). Used by
  `empty_as_none`, `Tagged::into_variant`, the WebSocketMessage first-match,
  and `jf_api::JsonBody<T>` (empty body → 400; plain-text errors until
  Phase 4). 65 tests. Phase 1 complete.
- P2.1: `jf_core::ExtraType`. Phase 2 re-planned by ADR 0003 (*arr layout
  instead of an Emby.Naming port); the Emby.Naming rule types and
  fancy-regex were removed again.
- P2.2–P2.5 (jf-naming, docs/arr-layout.md): `extensions` (is_video/audio/
  subtitle/image/nfo, stem), `FolderSidecar` (tvshow/season/movie.nfo,
  folder and season artwork), `VideoSidecar` + `owner()` (<stem>.nfo,
  <stem>-thumb, subtitles), `SubtitleSidecar` (title/copy/lang/tags),
  `extras` (folders + trailer/sample/theme files → ExtraType), fallback
  parsers `EpisodeFileName` (S01E01[-E03] / air date), `season_folder_number`,
  `TitleYear` (movie/series names), `ProviderId` tags. regex crate (no
  lookarounds needed). 87 tests. Phase 2 complete.
- P3.1 (jf-db): sqlx 0.9.1 (runtime-tokio, rustls with native roots —
  webpki-roots is CDLA-Permissive-2.0, not on our allow list), embedded
  `MIGRATOR`, `Database::connect`/`from_pool` (migrates), `Error`.
  Migration 0001: users (Jellyfin defaults, case-insensitive unique
  username, internal_id identity), user_permissions (row per kind, CHECK
  list), user_preferences (text[] values), access_schedules, api_keys,
  devices, device_options; enums stored as their names with CHECKs.
  `tests/users_schema.rs` via `#[sqlx::test(migrator = "jf_db::MIGRATOR")]`.
  sqlx-cli 0.9.1 installed in the agent workspace. 91 tests.
- P3.2 (ADR 0004): migration 0002 — `items` core (kind CHECK = BaseItemKind,
  parent/top_parent/owner/series/season links, presentation keys, ratings,
  dates, numbers, locked_fields text[], data jsonb, generated `search`
  tsvector + pg_trgm name index); side tables `episodes`
  (index_number_end, airs_*), `series` (status, air days/time), `audio_items`
  (album, lufs, normalization gain), `item_files` (size, mtime, container,
  dimensions, bitrate); `item_ancestors` closure with depth; `item_values` +
  `item_value_links` (position); `people` + `item_people`; `item_provider_ids`.
  jf-db build.rs reruns on migrations/ (migrate! embeds them). 96 tests.
- P3.3: migration 0003 — media_streams (all Jellyfin fields incl. Dolby
  Vision/HDR10+), chapters, attachments, item_images (type + index, unique),
  trickplay_infos, media_segments (end >= start), keyframes (bigint[]);
  `items.user_data_key` (trigger defaults it to the id) and `user_data`
  keyed by (user, data_key) with no FK to items, so watch state survives an
  item being re-created (Jellyfin's CustomDataKey); retention_date for
  pruning. 99 tests.
- P3.4: jf-core `name_enum!` (exact-name enums: ALL, as_str, Display,
  FromStr → `UnknownName`) for `ItemKind` (+ `dotnet_type_name`),
  `ExtraType`, `MediaType`, `MetadataField`, `SeriesStatus`; `ItemId` with
  Jellyfin's `GetNewItemId` (`PathCase`, program-data-relative keys; vectors
  from Python hashlib); `Item` grouped as ItemLinks/ItemNames/ItemRatings/
  ItemDates/MetadataSettings + Option side data (EpisodeData, SeriesData,
  AudioData, FileData). jf-db `ItemRepository` (`Database::items()`): get
  (one query, LEFT JOIN side tables), save (transactional upsert, None
  deletes side rows), delete, set_ancestors/ancestors. SQL in
  `crates/jf-db/queries/*.sql` via `query_file!`; `.sqlx/` committed. 108
  tests.
- P3.5: `ItemQuery` (parent children/descendants via closure, ids/exclude,
  kinds include/exclude, media types, series, folder/virtual, per-user
  played/favourite/resumable via `user_data_key` join, index numbers,
  years, genres/tags/studios ignoring case, people, search (tsvector OR
  ILIKE, LIKE-escaped), name-starts-with, premiere range, sort keys incl.
  per-user, NULLs first ascending like SQLite, id tiebreak, offset/limit,
  `TotalCount`). `ItemRepository::query` → `ItemPage`: page of ids with
  `count(*) OVER ()` + `get_many` (two statements; a count only past the
  end). `ItemRow` + `TryFrom` shared by get/get_many. 114 tests.
- P3.6 design review (user-approved): migration 0004 drops the tsvector and
  copied series/season names, adds `clean_name` (+ trigram indexes on it and
  lower(original_title)) and 24 permission columns with Jellyfin's defaults
  (user_permissions dropped). `jf_core::clean_name` = Jellyfin
  `GetCleanValue` with the Diacritics 4.0.17 table (generated, 277
  replacements; e.g. `Æ` stays as `æ`, `ß` stays). ItemQuery search is
  Jellyfin's (substring/LIKE-wildcards, relevance order, sort name + name),
  `Name` sort = clean_name, `SeriesSortName` joins the series row. 116
  tests. Phase 3 complete.
- P4.1a: `jf_core::ServerPaths` (Jellyfin layout: config/cache/log below the
  data dir unless given). jf-api `ConfigStore`: `system.toml`/`network.toml`
  hold the API's ServerConfiguration/NetworkConfiguration; missing keys take
  Jellyfin's defaults (`config_defaults`, ported from the C# initializers and
  constructors; the spec has none), atomic saves, `Arc` snapshots, BaseUrl
  normalized like the C# setter. jf-server: clap `StartupOptions` with
  Jellyfin's flags/env (`-d/-w/-C/-c/-l`, `JELLYFIN_*_DIR`), `DATABASE_URL`
  (value hidden in help), `--bind`/`JF_BIND` (default all interfaces on
  InternalHttpPort); logging to stdout + daily `log.YYYY-MM-DD.log`
  (LogFileRetentionDays files); connects + migrates the DB at startup.
- P4.1b: jf-api `AppState` (ConfigStore + Database), `ApiError` (Internal/
  Exception → text/plain "Error processing request."; Status → RFC 9110
  ProblemDetails), `RoutePaths` (case-insensitive canonicalization, literal
  segments beat parameters), `api_router` (`/health` only so far). jf-server
  `app(state, web_dir) -> Router`: outer router with only a fallback so its
  layers run before routing — `request_rewrite` (base-URL redirects via a
  port of `MakeRelativeUri`, base prefix strip, `/emby`/`/mediabrowser`,
  `/web` → 301, robots, route casing) and per-request `cors`; `/web` via
  ServeDir with index.html fallback inside /web only, HTML no-cache; bare
  404 elsewhere. Facts in docs/wire-format.md "HTTP shell". 134 tests.
- P4.1c: `ApiRoute { method, path, endpoint: fn(MethodFilter) ->
  MethodRouter<S> }` (generic only for tests), `ROUTE_TABLES` (empty so far)
  feeding `api_router` (methods on one path merged) and `api_route_paths`;
  `/health` is infrastructure outside the tables. `tests/route_tables.rs`:
  every row is a spec operation, no duplicates; the coverage document is
  generated there (`UPDATE_API_COVERAGE=1`) because xtask must not depend
  on jf-api. `cargo xtask api-coverage [--check]` runs that test.
  docs/api-coverage.md: 0 / 388. 137 tests.
- P4.1d: `TaskSupervisor` (jf-server): named tasks on a `JoinSet`, each
  with a child of one `CancellationToken`; exits, errors and panics logged,
  no restarts (nothing needs them yet); `shutdown(timeout)` cancels, drains,
  aborts stragglers. `shutdown_signal` waits for SIGINT/SIGTERM and cancels
  the root token (cancelling a child token never reaches the parent: the
  first wiring hung on SIGTERM because of that). main: graceful axum
  shutdown, 30 s grace, then tasks, then `Database::close`. Checked live:
  SIGTERM exits 0 within a millisecond. 139 tests.
- P4.1e: opt-in Unix socket (`UnixSocketSettings`, `SocketFile`; flags
  `--unix-socket[-path|-permissions]` or Jellyfin's
  `JELLYFIN_kestrel__socket*`, matched ignoring case like .NET), served
  beside TCP under one shutdown; a stale socket is replaced, any other file
  at the path stops startup (Jellyfin deletes it), the file is removed at
  exit. axum `http2` feature: cleartext HTTP/2 on both listeners.
  ADR 0006 (user decision 2026-11-19): plain HTTP only, internet access
  through a reverse proxy; HTTPS settings round-trip but do nothing
  (startup warns on `EnableHttps`); docs/deployment.md has an nginx
  example. Checked live: socket mode 660, `curl --http2-prior-knowledge`,
  SIGTERM removes the socket. 146 tests.
- P4.2a: forwarded headers → `jf_api::ClientOrigin` per request
  (`client_origin_layer`, `Forwarded`, `KnownProxies` + `IpFamilies`,
  `IpNetwork`, `ProxyCache`), ported from ASP.NET Core 9 source
  (raw.githubusercontent.com is reachable from the shell) and Jellyfin's
  `ConfigureForwardHeaders`; TCP served with `ConnectInfo<SocketAddr>`, the
  socket marked by `UnixSocketPeer`. Note: Jellyfin on a socket without
  KnownProxies sees every client as loopback; we use the proxy's last hop.
  Facts in docs/wire-format.md. 162 tests.
- P4.2b: jf-auth `parse_parts`/`authorization_parameters`, `url_decode`
  (.NET `WebUtility.UrlDecode`), `RequestCredentials::from_sources` with
  Jellyfin's legacy switches and token order; jf-api
  `request_credentials(headers, query, legacy)` and `QueryParams::joined`.
  Jellyfin's GetParts test cases ported. Facts in docs/wire-format.md
  "Credentials". 171 tests.
- P4.2c: jf-db `DeviceRepository` (create, by_access_token, update_seen) and
  `ApiKeyRepository` (create, by_access_token); jf-core `ServerIdentity`
  (device.txt id, "Jellyfin Server", 10.11.11) in `AppState`; jf-auth
  `AuthorizationInfo::resolve` with Jellyfin's device update rules;
  `has_token` is now "not white space" as Jellyfin's. 178 tests.
- P4.2d: jf-core `IpNetwork` (moved from jf-server, plus
  `parse_subnet`), `LocalNetwork` (Jellyfin's LAN rules),
  `PermissionKind`, `DynamicDayOfWeek` + `AccessSchedule::allows`,
  `UserAccess`; jf-db `UserRepository::access` (permission columns and
  schedules in one query, `queries/user_access.sql`); `AuthorizationInfo`
  now carries the device's `user`. 185 tests.
- P4.2f (database audit): migration 0005 `user_access` view (enabled
  permission names + schedule arrays) shared by `UserRepository::access`
  and `DeviceRepository::session_by_access_token` (token → device + user
  in one query; `AuthorizationInfo::resolve` uses it). `PoolOptions`
  (`--database-max-connections`/`JF_DATABASE_MAX_CONNECTIONS`, default 16;
  `--database-acquire-timeout`/`JF_DATABASE_ACQUIRE_TIMEOUT` seconds,
  default 5). `ItemRepository::query` runs in one `REPEATABLE READ READ
  ONLY` transaction. Live start checked. 185 tests.
- P4.2e: jf-api `RequestAuth::of` (authenticate once per request, cached
  in extensions; disabled/unknown → anonymous), `Policy` + `PolicyContext`
  (pure port of the six handlers), `Authorized<P>` extractor with policy
  markers (`DefaultPolicy`, `RequiresElevation`, ...), `ApiError::Bare`
  for the empty 401/403. LAN check builds `LocalNetwork` per request
  (a few subnet strings; no cache needed). Facts in docs/wire-format.md
  "Authentication and policies". P4.2 complete. 194 tests.
- P4.3a: jf-api `AddressSelector` (Jellyfin's `GetSmartApiUrl` →
  `GetBindAddress` with published overrides, bind interfaces and
  `FilterBindSettings`; `GetLocalApiUrl` with .NET `UriBuilder` port
  rules), `NetworkInterface::host_interfaces` (if-addrs 0.15, MIT/BSD),
  `PublishedOverride::parse`; `IpNetwork::prefix_length`,
  `LocalNetwork::lan_subnets`. Facts in docs/wire-format.md
  "LocalAddress". 201 tests.
- P4.3b: first API routes (`system_routes.rs`): `/System/Info/Public`,
  `/System/Info`, `/System/Ping` GET+POST, `/System/Endpoint`;
  api-coverage 5 / 388. `Negotiation` (MVC output formatter selection,
  Pascal/Camel profiles, text/plain strings). `ServerEnvironment` (paths,
  `--published-server-url`/`JELLYFIN_PublishedServerUrl`,
  `--package-name`, machine name, shutdown token) in `AppState`;
  `ServerPaths::internal_data_dir/metadata_dir/transcode_dir`; the server
  id moved to `<data>/data/device.txt` (Jellyfin's `DataPath`).
  `TcpConnection` connect info (both ends) and
  `ClientOrigin::is_local_connection`. Bug fixed: P4.2a never attached
  connect info to the TCP server (an edit missed a rustfmt-wrapped line),
  so every TCP client looked like loopback; `serve` moved into the lib and
  `tests/system_routes.rs` checks the client address over real TCP
  (mutation-checked: it fails without connect info). 214 tests.
- P4.3c: `/System/Info/Storage` (`folder_storage` via rustix `statfs`,
  DriveType table generated by `scripts/gen-drive-types.py` from .NET 9),
  `/System/Logs`, `/System/Logs/Log` (`log_files.rs`), `/System/Restart`,
  `/System/Shutdown` (`ServerEnvironment::stop`; restart = graceful stop
  then re-exec, checked live: same PID, second start). `ApiError::
  Validation` + `QueryParams::required` (MVC validation 400).
  api-coverage 10 / 388. 219 tests.
- P4.3d: Branding (`branding_routes.rs`): `/Branding/Configuration`,
  `/Branding/Css`, `/Branding/Css.css`; `BrandingOptions` in
  `branding.toml` via `ConfigStore::branding/save_branding`;
  `css_response` for `[Produces("text/css")]`. Empty CSS is 200 (not the
  documented 204). api-coverage 13 / 388. 221 tests.
- P4.3e: Localization (`localization_routes.rs`): Cultures, Countries,
  ParentalRatings, Options over `jf_core::localization` (data copied by
  `scripts/import-localization.py`: iso6392.txt, countries.json, the 45
  rating systems merged into ratings.json, options.json extracted from
  `LocalizationManager.cs`). P4.3 complete: api-coverage 17 / 388.
  229 tests.
- P4.4a: jf-auth `PasswordHash` (Jellyfin's PHC-like format, PBKDF2-SHA512
  210 000 / legacy SHA-1 verify, `needs_rehash`; Jellyfin's parse tests
  ported; hash crates at opt-level 3 in dev), `ensure_first_user` /
  `update_first_user` (`StartupUserError`); jf-core `normalize_username`,
  `is_valid_username` (exact .NET `\w` categories), `default_username`;
  jf-db migration 0006 `normalized_username` (unique, trigger fallback),
  `UserRepository::create_if_none/first/name_taken/rename/
  set_password_hash/password_hash`. 242 tests.
- P4.4b: Startup wizard routes (`startup_routes.rs`, 7 operations):
  Configuration GET/POST, RemoteAccess, User + FirstUser GET, User POST,
  Complete; `JsonBody` now follows MVC (415 for non-JSON Content-Type,
  validation 400s naming the parameter via `for_parameter`);
  `ServerEnvironment::account_name` (uid → /etc/passwd, else `USER`).
  `tests/startup_wizard.rs` walks the wizard; checked live (first user
  named after the process account). JXL build options recorded in ADR 0008
  (user decision). api-coverage 24 / 388. 244 tests.
- P4.5a: `UserDto` builder (`jf_api::user_dto`, GetUserDto rules incl.
  the never-copied `EnableLyricManagement`), jf-db `UserDetails` +
  `UserRepository::details/all_ids` (`queries/user_details.sql`, one
  query for any number of users). 245 tests.
- P4.5b: `POST /Users/AuthenticateByName` (`user_routes.rs`):
  `jf_auth::authenticate_by_name` (Jellyfin's check order, rehash,
  atomic lockout via `RETURNING old/new`), in-memory `SessionRegistry`
  (`AppState.sessions`, `AppState::new`, `is_in_local_network`),
  `jf_core::md5_guid` (.NET `GetMD5`, shared with `ItemId`), device token
  replacement. Tests: `jf-auth/tests/login.rs`, `jf-server/tests/
  user_login.rs` (login, token on `/System/Endpoint`, re-login revokes the
  old token, 400/401/403 cases). api-coverage 25 / 388. 254 tests.
- P4.5c: `UserController` management (`user_admin_routes.rs`,
  `user_update_routes.rs`, `user_policy_update.rs`, `user_checks.rs`): list,
  public, by id, Me, New, Delete, Password, Configuration, Update, Policy;
  hidden (`IgnoreApi`) routes in `HIDDEN_ROUTE_TABLES` (mounted, not counted
  as coverage): `{userId}` variants, Authenticate by id, EasyPassword.
  jf-db: create/delete/counts/update_configuration/update_policy,
  `revoke_user_tokens`; jf-auth: `change_password`, `LoginContext::
  new_session`. `tests/user_management.rs` (mutation-checked). api-coverage 35 / 388. 260 tests.
  Dev Postgres now 19.0 (binaries swapped in place; the RC cluster's data
  stayed compatible).
- P4.6a: Sessions (`session_routes.rs`, `session_activity.rs`,
  `SessionRegistry` with device capabilities, additional users, filters):
  GET /Sessions, POST /Sessions/Capabilities (+ /Full), /Sessions/Logout,
  /Sessions/{id}/User/{userId} (POST, DELETE), GET /Auth/Providers,
  /Auth/PasswordResetProviders. Custom device names, user activity touch,
  `CanAccessDevice` with the capabilities clause. gen-model: delimited
  list codecs (`manual::delimited`). `tests/sessions.rs` (mutation-checked). api-coverage 43 / 388. 266 tests.
  Correction to the earlier note: `ClientCapabilitiesDto` defaults
  `SupportsPersistentIdentifier` to false; only the query form and
  `ClientCapabilities` default to true.
- P4.6b: `device_routes.rs` (GET/DELETE /Devices, /Devices/Info,
  GET/POST /Devices/Options with live session renames) and
  `api_key_routes.rs` (GET/POST/DELETE /Auth/Keys); jf-db
  `device_listing.rs`, migration 0007 (device options id), API key list and
  delete. `tests/devices_and_keys.rs` (mutation-checked). api-coverage 51 / 388. 269 tests.
- P4.6c: QuickConnect (`quick_connect.rs` store, `quick_connect_routes.rs`:
  Enabled, Initiate (+ hidden GET), Connect, Authorize,
  /Users/AuthenticateWithQuickConnect); login's session start moved to
  `client_fields.rs` (`ClientFields`, `start_session`) and shared with
  `AuthenticateDirect`. `tests/quick_connect.rs` (mutation-checked). api-coverage 56 / 388. 274 tests.
  Phase 4 complete.
- P4.7 hardening (M1 review A–H, J; user-approved): loopback proxy trust
  and a warning for ignored forwarding; admin-only restart; per-address
  login throttling (429) and no admin auto-lockout; dummy hash for
  unknown names; current password for self-change; QuickConnect refuses
  disabled users; device tokens stored as SHA-256 (migration 0008);
  Argon2id password hashes (PBKDF2 verifies, rehashed on login); clearer
  error statuses. Dev Postgres re-initialised on 19.0. 284 tests.

- P5.1: jf-probe container sniffing and native MP4/MOV/M4A probing
  (ADR 0009: own seeking box reader, `mdat` never read). `ProbeResult`
  mirrors ffprobe JSON; ffmpeg 6.1 `mov.c` rules for edit lists, stream
  and format bit rates, frame rates, languages, metadata keys, QuickTime
  and Nero chapters. Fixtures + generator (`scripts/gen-probe-fixtures.sh`,
  `testdata/media`); `tests/mp4_fixtures.rs` compares every container field
  with ffprobe (mutation-checked); AC-3/E-AC-3 bit rate left to P5.4.
  Fixtures regenerated with jellyfin-ffmpeg 7.1.4 after P5.2 (user
  allowed the download); all match its ffprobe (7.1 adds the `multilayer`
  disposition and `nb_stream_groups`).

- P5.2: native Matroska/WebM probing (EBML reader: top-level walk plus
  seek heads, clusters scanned for first block times only, attachment data
  skipped). ffmpeg 6.1 rules for codec ids (incl. VfW/ACM), track flags,
  frame rates from DefaultDuration, tag naming (case-insensitive keys,
  language suffixes, target-type prefixes), chapter filtering and open
  ends, attachments and attached pictures. Shared `FormatTiming` (ffmpeg
  `estimate_timings`, now used by MP4 too, which also fixed the bit rate to
  truncate), `Rational` (`av_reduce`), `CodecTag`. Four new fixtures incl.
  the hand-built `edge_cases.mkv`; `tests/probe_fixtures.rs` covers all
  ten (mutation-checked). First-block analysis window is an approximation
  (ADR 0009).

- P5.3a: decision per container (ADR 0009: native readers; TS and ASF go
  to ffprobe for now). Native WAV/RF64/BW64 (PCM/A-law/µ-law; INFO, bext,
  cue/adtl chapters, ffmpeg's sample-count rules) and FLAC (STREAMINFO,
  Vorbis comments with repeated keys and OGM chapters, cue sheets,
  pictures incl. base64 and oversized blocks). Shared `Metadata`,
  `ChapterList`, `AttachedPicture`, `WaveFormat` (now also Matroska ACM),
  and `FormatTiming`'s bit-rate estimate. Matroska image attachments get
  ffmpeg's 90000/1 frame rate. Six fixtures (two hand-built by
  `scripts/make-edge-audio.py`); all sixteen match ffprobe
  (mutation-checked).

- P5.3b: native MP3/MP2 probing:
  - ID3v2.2/2.3/2.4: encodings, first-frame-wins text frames, TXXX, COMM,
    USLT, genres, unsynchronisation, extended headers, the v2.4
    size heuristic, merge_date, APIC pictures, CHAP chapters, PRIV tags;
  - ID3v1 when there is no ID3v2;
  - Xing/Info/VBRI frames and VBR bit rate, LAME encoder delay as the
    start, the encoder tag when the CRC matches, the junk scan,
    bit-rate durations without a VBR header;
  - ID3v2 in front of FLAC (its tags used when FLAC has none).
  Six fixtures (three hand-built); all 22 match ffprobe except the ID3
  picture size, which comes from decoding (P5.4). Mutation-checked.

- P5.3c: native Ogg probing:
  - pages with CRC checks and resync; packets across pages, with an
    orphaned tail dropped;
  - Vorbis, Opus and FLAC headers; stream-level Vorbis comments, OGM
    chapters and base64 pictures;
  - start from the first data page (Vorbis setup-header mode scan, Opus
    TOC), duration from the last granule (`ogg_get_length`).
  Four fixtures, including a hand-cut Vorbis stream with a positive start;
  all 26 match ffprobe. Mutation-checked, except Vorbis short/long block
  switching, which no fixture exercises.

- P5.3d: AVI stays on the ffprobe fallback (ADR 0009). ffprobe's AVI
  bit rates, frame counts and durations come from the whole index, which
  would mean porting about 1,000 lines for a legacy format. Phase 5.3
  complete.

- P5.4a: H.264 headers, MP4 and Matroska:
  - SPS/PPS from `avcC` (or Annex B) and the first frame: profile names
    (constraint flags numbered from set0 in bit 0), level, pixel format
    (yuvj for full range, gbrp for RGB 4:4:4), bit depth, colour from the
    VUI over the container's, SAR, field order (SEI `pic_struct`, else
    field POCs); `refs` is always 1, as ffprobe prints it;
  - MP4 `colr`, `fiel`, `pasp`, track size and the tkhd×mvhd display
    matrix ("Display Matrix" side data); Matroska display size, crop
    ("Frame Cropping" side data), stereo multipliers, `FlagInterlaced`/
    `FieldOrder` (with the Lavf 57.36–51 swap) and `Colour`;
  - twelve new one-second fixtures (profiles, 10-bit, 4:2:2, 4:4:4, full
    range, BT.2020, MBAFF tt and bb, SAR in both containers, rotation,
    container-only colour). The test now fails on any fixture it doesn't
    list. Mutation-checked.
  Not covered: Matroska "Stereo 3D" side data (ffprobe prints none for
  mono; no fixture has stereo), and blocks with `ContentEncodings`, whose
  first frame isn't parsed.

- P5.4b: HEVC headers and Dolby Vision records, MP4 and Matroska:
  - values as the decoder exports them when it opens (no parser runs
    for HEVC in either container): the lowest-id SPS in `hvcC` (or Annex
    B, or the first frame without one), its profile (the first compatible
    one for profile 0), level, output size, pixel format (yuvj420p only
    at 8-bit 4:2:0, gbrp for RGB 4:4:4, gray for 4:0:0), SAR, and colour
    that replaces the container's (limited range without a signal type;
    an alternative-transfer SEI in the extradata over the VUI transfer);
  - "DOVI configuration record" side data from MP4 `dvcC`/`dvvC`/`dvwC`
    and Matroska `BlockAdditionMapping`s;
  - the H.264 VUI start and NAL splitting are now shared (`CommonVui`,
    `nal_units`);
  - thirteen new fixtures (Main 10 PQ, HLG, full range, 4:4:4, 4:2:2
    10-bit, gray, GBR, SAR, container-only colour, profiles 8.1 and 5 in
    both containers; `scripts/add-dovi-record.py` adds the records, since
    ffmpeg's Matroska muxer drops them on a copy). Mutation-checked.
  Not covered: Matroska mastering/content-light side data, HEVC parser
  field order (only with an MP4 `stss` that lists no key frames), and
  layer-1 SPSs (MV-HEVC).

- P5.4c: AV1, VP9 and picture sizes (PLAN split: MPEG-2/MPEG-4 move to
  P5.4d, audio to P5.4e):
  - AV1 from the `av1C` sequence header (or the first sample's), as
    libdav1d exports it when it opens and the parser repeats it: profile,
    `seq_level_idx[0]`, maximum frame size, pixel format (gray, RGB for
    sRGB 4:4:4), colour replacing the container's;
  - VP9 from the first frame's header (a superframe's first frame):
    profile, size, pixel format (4:4:0 and RGB too), range and matrix;
    primaries and transfer stay the container's (Matroska `Colour`, MP4
    `vpcC` or `colr`);
  - attached pictures sized as the decoder sizes them (JPEG start of
    frame, PNG `IHDR` before image data) over the container's: ID3 and
    FLAC pictures, Matroska image attachments, and MP4 `covr` items, which
    now become attached-picture streams (they were missing);
  - every video stream prints `level` (-99 when unknown);
  - twelve new fixtures (AV1 10-bit and full range; VP9 4:4:4, 4:4:0,
    10-bit, 12-bit 4:4:4, GBR, full range, container colour in both
    containers; an `covr` cover; JPEG and PNG attachments); the ID3
    picture-size gap is gone. Mutation-checked.
  Found on the way, not fixed: MP4 `r_frame_rate` for irregular sample
  durations (a WebM-to-MP4 copy: ours 48000/1999, ffprobe 24/1), from
  ffmpeg's frame-rate guess (`ff_rfps_calculate`).

- P5.4d: MPEG-1/2 and MPEG-4 part 2 headers, MP4 and Matroska, as the
  decoder sets them on the first picture (after the extradata):
  - MPEG-1/2: profile and level from the sequence extension, size,
    4:2:0/4:2:2/4:4:4, limited range, display-extension colour over the
    container's, the decoder's aspect ratio (MPEG-1 table, MPEG-2 DAR
    rules, `av_image_check_sar`), the parser's first-packet field order
    (Matroska and MPEG-1 in MP4; MPEG-2 in MP4 has no parser), the
    stream bit rate the decoder (MPEG-1) or parser sets, and the "CPB
    properties" side data `avformat_find_stream_info` adds from the VBV
    size and constant rate;
  - MPEG-4: profile and level from the visual object sequence (simple
    level 8 is 0), the VOL's aspect ratio and size, the visual object's
    signal type over the container's colour; VfW tracks' extradata after
    the bitmap header;
  - seven new fixtures (DVD-style interlaced MPEG-2, 4:2:2, MPEG-2 in
    MP4, MPEG-1, XviD-style ASP, simple profile in MP4, interlaced
    MPEG-4), unit tests for the buffer extension, parser field order and
    simple level 0. Mutation-checked.
  Not covered by a fixture: the parser's field order when the container
  has none (ffmpeg's muxers always write one), Matroska VfW MPEG-4, and
  MPEG-4 studio profiles.

## P5.4e
- Audio codec fields in every native reader (MP4, Matroska, WAV, FLAC,
  MP3, Ogg) through `audio::AudioParams`: `channel_layout`
  (`ChannelLayout`, named as `av_channel_layout_describe` names it, or
  spelled out), `bits_per_sample` (`av_get_bits_per_sample`, printed for
  every audio stream), `bits_per_raw_sample`, `profile`, and bit rates the
  decoder sets.
- Per codec: AAC from the AudioSpecificConfig (profile = object type, or
  HE-AAC when SBR is signalled explicitly or by a sync extension at
  another rate; layout by channel configuration; Matroska without
  CodecPrivate builds it from the codec id); AC-3/E-AC-3 from the first
  packet (acmod + LFE, E-AC-3 dependent frames' channel map, summed bit
  rates, "Dolby Digital Plus + Dolby Atmos" from the additional-info
  flag); MPEG audio mono/stereo and the first frame's bit rate; FLAC
  depth and layout (a `WAVEFORMATEXTENSIBLE_CHANNEL_MASK` comment wins);
  ALAC depth and layout; Opus mapping families 0/1/255; Vorbis layouts;
  PCM keeps the container's layout (WAV extensible mask, QuickTime `chan`
  bitmap/mono/stereo), 24/32-bit integer PCM reports its depth, and
  fixed-width codecs without a bit rate get rate × channels × bits;
  DTS core bit rate unless an extension substream follows.
- The AC-3/E-AC-3 bit-rate gap is closed (`BITSTREAM_GAPS` is empty).
- 16 new fixtures (AAC 5.1 and stereo, AC-3 and E-AC-3 5.1, MP2, FLAC
  24-bit 5.1 and 7.1, ALAC 24-bit, Opus 5.1 and stereo-in-MP4, Vorbis
  5.1, PCM s24 in Matroska, s32 5.1 WAV, big-endian PCM in MOV, DTS and
  TrueHD 5.1). Unit tests for E-AC-3 dependent frames with Atmos, DTS-HD
  detection, `chan`, and the AAC sync extension. Mutation-checked.
- Not covered: HE-AAC fixtures (jellyfin-ffmpeg's libfdk_aac has no SBR),
  implicit SBR/PS (found only by decoding frames), QuickTime `chan`
  layout tags other than mono/stereo, DTS/TrueHD profiles and layouts
  (P5.4f).
- Style: `mpeg12_params` takes a `Parser` enum instead of a bool.
- Session tooling rebuilt after a container replacement:
  docs/dev-environment.md (Rust 1.99.1, PostgreSQL 19 from PGDG with a
  `jf` database, sqlx-cli 0.9.0, cargo-deny 0.22.3, jellyfin-ffmpeg 7.1.4
  in /home/claude/tools).

## P5.4f: DTS and TrueHD/MLP
- `audio/dts_core.rs`: core-only DTS reports profile "DTS", the core
  layout (audio mode + LFE, surrounds as side channels) and its bit rate.
  Core extensions (the header's extension flag) or an extension substream
  (after the core, at its size rounded up to 4, or alone) return
  `ProbeError::Unsupported`, so the file goes to ffprobe: their profiles
  and layouts need XLL/LBR parsing, and no encoder exists for fixtures.
  `matroska_audio::apply` now returns a `Result` to carry that.
- `audio/mlp_major_sync.rs`: the TrueHD/MLP major sync gives depth,
  sample rate (MP4 `mlpa` entries store it so 16.16 reads 0), the layout
  of the substream the decoder outputs (mlpdec's substream mask rules,
  including the mono/stereo special cases) and "Dolby TrueHD + Dolby
  Atmos" for a fourth substream flagged as spatial.
- `AudioParams` gained `sample_rate`.
- Fixtures: DTS stereo, TrueHD stereo in MP4, MLP 5.1; `dts`, `truehd`
  and `mlp` are compared field by field. Unit tests for Atmos, layouts,
  LFE and the DTS fallbacks. Mutation-checked.

## P5.5a: per-stream normalizer
- jf-core: `MediaStream` (with `StreamFlags`, `AudioFields`,
  `VideoFields`, `DolbyVisionConfig`) and `MediaStreamType`. Localized
  labels, display titles and video range are not stored: the DTO layer
  computes them, as Jellyfin does after reading streams back.
- jf-probe `normalizer`: `media_stream(stream, format, ProbedItem)` ports
  `GetMediaStream`: stream types (pictures in audio items and still-image
  codecs are embedded images, MJPEG is video only with a codec tag),
  aspect ratio names and the anamorphic rules, `float` frame rates, bit
  depth (with the YUV pixel-format table), bit rates (stream, container
  for video and audio items, then mkvmerge `BPS`/`NUMBER_OF_BYTES` over
  `DURATION`), subtitle codec names, handler-name titles, disposition
  flags. Int fields Jellyfin fills from defaults (level 0, `is_avc`
  false, width 0) are `Some`. Tags are looked up ignoring case; numbers
  and `TimeSpan`s parse like .NET.
- Tests on the fixtures' ffprobe oracles and hand-made streams;
  mutation-checked. jf-probe now depends on jf-core.
- The C# sources come from raw.githubusercontent.com at the v10.11.11 tag
  into `.agent-tmp/jfsrc/` while `reference/` is missing.

## P5.5b: MediaInfo normalizer
- jf-core: `MediaInfo` (container, size, bit rate, runtime, streams,
  attachments, chapters, TS timestamp, 3D format, `EmbeddedMetadata`),
  `MediaAttachment`, `Chapter`, `VideoType`, `Video3DFormat`,
  `TransportStreamTimestamp`, `remove_diacritics`, and
  `ordinal_ignore_case` (.NET's simple-uppercase comparisons and
  case-insensitive `Replace`).
- jf-probe `normalizer::media_info(probe, ProbedFile)`: container names
  (`NormalizeFormat` with the WebM codec check), streams with the
  unknown-subtitle filter, attachments and attached pictures, merged
  case-insensitive tags (tag stream, then format), titles, numbers,
  dates (`TryParse` for ISO 8601 and invariant forms, then `yyyy`),
  album, artists (whitelist, featuring, `DistinctNames`), genres,
  copyright studios, iTunes EXTC rating, WTV tags (with Jellyfin's
  year-for-broadcast-date quirk), runtime (audio: first audio stream),
  chapters rounded to milliseconds, TS timestamps from the first 197
  bytes, `stereo_mode`, estimated audio bit rates and the inferred total.
- chrono added to jf-probe. Tests on oracles and hand-made probe
  results; mutation-checked.

## P5.5c: people and audio tags (Phase 5 done)
- jf-core: `Person`, `PersonKind`, `MetadataProvider`;
  `EmbeddedMetadata` gained people and provider ids.
- jf-probe normalizer: `SetAudioInfoFromTags` (credits in Jellyfin's
  order, performers by `Name (instrument)` with invariant `ToTitleCase`,
  album artists falling back to artists, track/disc numbers replacing
  episode numbers, label studios, first MusicBrainz id), WTV
  `WM/MediaCredits` actors, and the `iTunMOVI` plist read event by event
  with Jellyfin's quirks (the last key is never processed, each key
  replaces the people, a malformed document keeps what came before).
- quick-xml 0.42.0 added to the workspace (MIT) and, with regex, to
  jf-probe. Unit and oracle tests; mutation-checked.

## ADR 0012: data fixes in the normalizer
- Policy from the user: wire shape must match Jellyfin; values from
  parsing user data may be corrected where Jellyfin is plainly wrong.
  PLAN 3.4 updated.
- Fixed: iTunMOVI (every key counts, credits add up), WTV premiere date
  from the broadcast time, no stray "|" artist, nine-digit Matroska
  `DURATION` tags give bit rates.

## P6.1: common NFO parser
- jf-core: `dotnet_text` and `dotnet_date` (moved from jf-probe's
  normalizer: `int`/`long`/`float` parsing like .NET, `DateTime.TryParse`
  forms, `TryParseExact("yyyy-MM-dd")`), `ImageType`, `ProviderIds`
  (Jellyfin's `TrySetProviderId`: built-in names canonicalized, keys
  unique ignoring case; ids trimmed, ADR 0012).
- jf-library `metadata`: a tolerant quick-xml element tree (several
  roots, stray or mismatched end tags, truncated files keep what was
  read), `NfoData` (names, overview, ratings, dates, runtime, locks,
  countries, studios, genres, tags, trailers, people, provider ids,
  images) and `apply_common`, the port of `BaseNfoParser`'s shared
  elements with `GetPersonFromXmlNode`, `GetStringArray`,
  `PeopleHelper.AddPerson` merging and `FetchThumbNode`. Play state and
  `<fileinfo>` are ignored (PLAN section 1).
- Tests on the Radarr and Sonarr fixtures and hand-written elements;
  mutation-checked.

## P6.2: series, season and episode NFOs
- `read_series` (`tvshow.nfo`): `<id>` with TMDB/TVDB/IMDB attributes and
  IMDb-looking content, `<status>` (enum names, Pilot/Returning,
  Cancelled), `<airs_dayofweek>` (Daily or a day), `<airs_time>`,
  `<namedseason>` kept as season names for the seasons; IMDb, TMDB and
  TheTVDB links after the XML (`ProviderIdParsers`, including its
  first-eight-digits quirk).
- `read_season` (`season.nfo`): `<seasonnumber>`, `<seasonname>`.
- `read_episode`: numbers, airs-before/after, `<showtitle>`; Kodi
  multi-episode files as several `<episodedetails>` roots: highest
  episode number as the end, names, original titles and overviews joined
  with " / " (without Jellyfin's leading " / " when the first has none,
  ADR 0012).
- Tests on the Sonarr fixtures and hand-written documents;
  mutation-checked.

## P6.3: movie NFOs
- `read_movie`: `<id>` (shared with series as `read_kodi_id`), `<set>`
  as a collection (old text form or `<name>`, first text wins, trimmed,
  ADR 0012; `tmdbcolid`), `<artist>`/`<album>` for music videos, IMDb
  and TMDB links after the XML. `VIDEO_TS.nfo` is out of scope (DVD
  folders are not items, ADR 0003); file pairing is jf-naming's.
- Radarr fixture test; mutation-checked.

## P6.4a: artist and album NFOs
- `read_item_nfo`: NFOs Jellyfin reads with the plain `BaseNfoParser`
  (`artist.nfo`, `album.nfo`), MusicBrainz ids from their
  `<musicbrainz...id>` elements.
- `reference/server` restored by cloning jellyfin at v10.11.11 (public;
  the command is in docs/dev-environment.md). P6.4 split into a/b in
  PLAN.

## ADR 0013: audio tags read like ATL
- Music tags follow ATL 7.9's reading rules on jf-probe's own tag
  readers instead of lofty; P6.4b split into b1 (raw fields), b2 (ATL
  view), b3 (`AudioFileProber` port).

## P6.4b1: raw tag fields
- jf-probe `RawTags` on `ProbeResult` (not serialized): ID3v2 frames
  (version, id, bytes after unsynchronisation; encrypted/compressed
  skipped), the ID3v1 block, APEv2 items from MP3 tails (new
  `ape_tag::read_tail`, located like ATL: before an ID3v1 tag), Vorbis
  comments from FLAC and every Ogg stream (names Latin-1 as written,
  values UTF-8), MP4 `ilst` items (Latin-1 atom names, `mean`/`name`,
  data atoms with type), Matroska top-level SimpleTags with
  `TargetTypeValue` (parsed now; 30 when absent, as ATL).
- Fixture and unit tests; mutation-checked.

## P6.4b2: the ATL view of audio tags
- jf-library `metadata::audio_tags`: per-format decoders into ATL's
  `TagData` (ID3v2 encodings and BOMs, v2.4 NUL-separated values, v2.3
  kept whole, TXXX keys, genre numbers with ATL's own genre names, USLT
  and SYLT lyrics; ID3v1; APEv2; Vorbis with repeats joined; MP4 classes,
  `trkn`/`disk`, one-based `gnre`, `----` keys; Matroska
  `<target>.<name>`), ATL's field maps, `MetadataHolder.Date` (longest
  recording date first, year + ddMM, digit-only forms), track/disc via
  `ParseFirstIntegerPart`, and `atl_track` merging ID3v2, APE, native and
  ID3v1 in that order. Fixes (ADR 0012): no 0001-01-01 date; BOMs in
  later ID3v2.4 values dropped.
- jf-library depends on jf-probe. Unit and fixture tests;
  mutation-checked.

## P6.4b3: AudioFileProber port
- `metadata::read_audio_tags(AtlTrack, probe metadata, AudioTagOptions)`
  -> `AudioTags`: title/album/numbers/year with the probe as fallback
  (cut at NUL), premiere date (ATL date, else January 1 of the year),
  album artists/performers/composers merged with `PeopleHelper` rules,
  `PreferNonstandardArtistsTag` (ARTISTS/ALBUMARTISTS), custom delimiters
  with the whitelist and `DistinctNames`, genres, ReplayGain gain (dB
  suffix), MusicBrainz ids (Vorbis name, Picard name, Matroska `track.`
  fallback, first value; recording id from a MusicBrainz UFID), and the
  lyrics to extract (first synchronized as LRC, else text; SRT skipped;
  text classified like `LyricsInfo.Parse`, LRC A2 beats kept as text).
- Values only: the replace-or-fill decision (`ReplaceAllMetadata`, locked
  fields, existing values) belongs to the merge step (P6.6). Blank
  artist names are dropped (ADR 0012).
- Unit and synthetic tests; mutation-checked.

## P6.5: local artwork
- `metadata::local_images(ImageOwner, folder entries, extrafanart entries)`
  ports `LocalImageProvider`: primary names per kind (poster/folder/
  cover/default plus show, movie or the music names), the file named like
  the item, `<stem>-` prefixes (required in mixed folders), logo/clearlogo,
  clearart, disc/cdart/discart, banner, landscape/thumb, backdrops
  (`<stem>-fanart`, fanart/background/art with -1..-20 numbering that
  stops after three misses, `extrafanart/`, backdrop1..), season images
  from the series folder (`season01-poster`, `season-specials-poster`,
  name-based), persons primary only; extension order png, jpg, jpeg,
  webp, tbn, gif, svg. `episode_images` ports the episode provider
  (`<name>`/`<name>-thumb`, also in `metadata/`). Pure: callers list the
  folders. Embedded cover extraction noted under P9.1.
- Tests on *arr/Kodi layouts; mutation-checked.

## P6.6: local metadata merge rules
- `metadata::ItemMetadata`: the item fields local metadata can set
  (names, overview, ratings, dates, numbers, lists, people, provider ids,
  kind fields, locks and preferences), with adapters from `NfoData` and
  the series, season, episode and movie NFOs.
- `metadata::merge` ports `MetadataService.MergeBaseItemData` plus the
  kind overrides (replace or fill; locked fields Name, Genres,
  OfficialRating, Overview, Cast, Runtime, Studios, Tags,
  ProductionLocations; `MergePeople`; settings and date added).
  `apply_local_metadata` follows the scan order (NFO into a temporary
  item, the item's values fill its gaps, the result replaces the item
  except locked fields; a locked item is untouched). Deviation: the NFO's
  season number beats the path's (PLAN section 1), Jellyfin keeps the path's.
- `metadata::apply_audio_tags` ports `AudioFileProber`'s assignment
  rules (replace-all versus scan, Cast/Name/Genres locks, fill when empty);
  the year-only premiere date moved here from the reader.
- Precedence test table (`tests/metadata_merge.rs`); mutation-checked.

## P7.0: write path for scans
- `ItemRepository::save_many(&[Item])`: one transaction, one set-based
  statement per table (`queries/item_save.sql` and the four side tables,
  `unnest` of per-column arrays, `text[]` columns as `jsonb[]`); rows equal
  to the stored ones are not rewritten, deletes only hit rows that exist.
  Returns the rows written; `save` is a one-item batch. Items in a batch
  may link to each other in any order (links are checked at statement end).
- Ancestors: `save_ancestors(&[ItemAncestors])` makes each item's rows
  match its list (delete unwanted, insert new, update changed depths) in
  one statement; `set_ancestors` now moves the item's whole subtree in one
  statement (descendants keep their rows below the item and take its new
  ones above).
- Tests compare every row's `xmin` to prove an unchanged rescan writes
  nothing, plus write counts for changes and moves; mutation-checked.

## P7.1a: library storage
- ADR 0014: libraries are rows (`libraries`: id, name, type, options as
  JSON with Jellyfin's property names) instead of `root/default/<Name>`
  directories; `PathInfos` is the only list of media folders; the id is
  the `CollectionFolder` id at creation and survives renames.
- jf-core: `Library` (`locations()` sorted ordinally; Jellyfin sorts the
  shortcut targets with the culture comparer), `LibraryType`
  (`CollectionTypeOptions`, lowercase names), `LibraryOptions` with the C#
  constructor defaults (`MediaPathInfo`, `TypeOptions`, `ImageOption`,
  `EmbeddedSubtitleOptions`); serde added to jf-core, and `name_enum!`
  enums (de)serialize as their names. A missing property takes its default.
- jf-db: migration 0009, `LibraryRepository` (all, get, by_name, insert
  refusing taken ids/names, rename with `RenameOutcome`, update_options,
  delete), `Error::Json`.

## P7.1b: library service and LibraryStructureController
- jf-library `VirtualFolders` (Jellyfin's virtual-folder rules on the
  `libraries` table): names trimmed and cleaned like `GetValidFilename`,
  taken names numbered (`Movies2`), media folders must exist, rename
  keeps the id, `UpdateMediaPath` changes nothing (as in Jellyfin),
  `UpdateLibraryOptions` keeps media folders the new options leave out
  (Jellyfin keeps their shortcuts, so they stay scanned). `LibraryError`
  maps to Jellyfin's exceptions (400/404).
- jf-api `/Library/VirtualFolders` (8 endpoints, `FirstTimeSetupOrElevated`):
  bodies read into jf-core `LibraryOptions` so missing properties take
  Jellyfin's defaults; `collectionType` binds case-insensitively and by
  number; `paths` replaces `PathInfos`; rename 404/409 send Jellyfin's
  messages as string results; `RefreshStatus` is `Idle`. `JsonBody` now
  also works as an optional body (an empty body is `None`).
  `refreshLibrary` is parsed but starts nothing until the scanner (P7.6).
- Tests: service (DB), endpoints through the HTTP shell, the options'
  JSON matching the wire DTO; mutation-checked.

## P7.2a: ignore rules
- jf-library `ignore`: `is_ignored_path` (Jellyfin's `IgnorePatterns`
  glob list with a small matcher for its `**/` shapes, case ignored),
  `is_core_ignored` (`CoreResolutionIgnoreRule`: patterns, extras folders
  below a library's top level via jf-naming, `theme.<audio>`; the program
  data root exception is dropped, ADR 0014), `DotIgnoreRules` (`.ignore`
  files as the .NET `Ignore` library matches them: whole path, case
  ignored, last match wins, unanchored names match any segment, invalid
  rules skipped by an approximation of .NET regex escape errors, no
  usable rule ignores everything).
- Ported `IgnorePatternsTests`, `CoreResolutionIgnoreRuleTest` (without
  the application folder case) and `DotIgnoreIgnoreRuleTest`;
  mutation-checked.

## P7.2b: folder walker
- jf-library `walk`: `walk(root, WalkOptions)` lists a media folder's tree
  into a `FolderTree` (folder -> `ScannedEntry`s sorted by path: length,
  mtime, directory flag following symlinks, `ignored`). Ignored entries
  stay listed (artwork reads `extrafanart`) but are not descended.
  Entries are judged by `is_core_ignored` (root entries as top level) and
  the nearest `.ignore` (the folder's own, else inherited; the root's
  ancestors searched once); a folder is judged by the rules found from
  itself, so an empty `.ignore` skips its folder. Folders are read by a
  `JoinSet` bounded by a semaphore; canonical paths stop symlink loops;
  unreadable subfolders are logged and empty.
- Tests on temporary trees (ignore marking, `.ignore` precedence, loops,
  parallelism); mutation-checked.

## P7.3: movie resolver
- jf-library `resolve::resolve_movies(&FolderTree)` -> `ResolvedMovie`s
  (video path, own folder or mixed, name and year from `TitleYear`,
  Tmdb/Imdb from ID tags with the own folder first, NFO `movie.nfo` then
  `<stem>.nfo` with exact names as `GetMovieSavePaths`, extras). A folder
  below the media folder with one movie video and no other subfolders is
  the movie's own folder; otherwise each video is a mixed-folder movie and
  subfolders are searched (Jellyfin `FindMovie`/`ResolveVideos`, ADR 0003
  subset: no disc rips, stacks, versions; `\bsample\b` files skipped).
  Extras of own-folder movies: extras folders' media files, and
  `trailer.`/`sample.<video>`, `theme.<audio>` files not skipped by the
  ignore patterns. Without an NFO the name drops the year and tags
  (Jellyfin keeps the raw folder name), per ADR 0003's fallback.
- The walker now lists extras folders below the top level (ignored as
  items, read for their owner's extras).
- Tests on Radarr-style trees, Jellyfin's `MovieResolverTests` case
  ported; mutation-checked.

## P7.4: TV resolvers
- jf-library `resolve::resolve_series(&FolderTree, season_zero_name)` ->
  `ResolvedSeries` (folder, `TitleYear` name/year, Tvdb/Tmdb/Imdb tags,
  `tvshow.nfo`, series extras) with `ResolvedSeason`s (`season_folder_number`,
  "Season N" or the library's season-zero name, `season.nfo`) and
  `ResolvedEpisode`s (any non-extra video below the series, nested folders
  included; numbers and title from `EpisodeFileName`, the season folder's
  number when the name has none, season 1 when numbered or dated without a
  season folder; `<stem>.nfo`). NFO numbers still win (scanner, P6.6).
- Differences from Jellyfin: other folders under a series are plain
  folders (Jellyfin makes nameless seasons); files at the library top are
  skipped (Jellyfin makes series-less episodes); season names are English
  until localization strings exist.
- Shared resolver lookups moved to `resolve/folder_files.rs`.
- Tests on Sonarr-style trees with both `EpisodeResolverTest` cases
  ported; mutation-checked.

## P7.5: music resolvers
- jf-naming `is_disc_folder` (Jellyfin `AlbumParser.IsMultiPart`, with
  `MultiDiscAlbumTests` ported).
- jf-library `resolve::resolve_music(&FolderTree)` -> `ResolvedMusic`:
  artist folders (`artist.nfo`, a release-type subfolder such as
  `Albums`/`Singles`, or a non-disc album subfolder; not inside another
  artist or album), album folders (audio files directly, or only disc
  folders with music; `TitleYear` name/year, `album.nfo`, artist folder),
  tracks (every audio file but `.cue`, with album and artist folders).
  Names, numbers and album artists come from embedded tags at scan time
  (P7.6); folder names are the fallback. Jellyfin's `ArtistSubfolders`
  check in `MusicAlbumResolver` compares a full path with a name and never
  matches, so it is not ported. `AudioResolverTests` cover audiobooks
  (books libraries) and are not ported.
- Tests on Lidarr-style trees; mutation-checked.

## P7.6a: item keys
- PLAN: P7.6 split into a-e (keys, item building, metadata on scan, scan
  run, benchmark).
- jf-core `sort_name` (`SortInput`, `SortOptions` from the server's sort
  settings): forced names chunked and lowercased; `CreateSortName`
  (remove words at start/middle/end, remove and replace characters,
  `ModifySortChunks`: digit runs (Unicode Nd, as `char.IsDigit`) padded to
  ten, diacritics removed); Season `0000`, Episode `000 - 0000 - Name`,
  Audio `0000 - 0000 - Name`, Person trimmed name. ICU transliteration of
  names still not ASCII is not done (as Jellyfin without ICU).
- jf-core `item_keys`: user data keys for videos (and extras), series,
  seasons, episodes, tracks, albums and artists, and presentation keys
  (series grouping with language and library ids, seasons, artists), as
  Jellyfin's overrides build them; the stored key is the first.
- `BaseItemTests.BaseItem_ModifySortChunks_Valid` ported; tests for every
  kind; mutation-checked (one equivalent mutant: padding a 10-digit run).

## P7.6b: item building
- jf-library `build::library_items(&BuildContext, media folder trees)` ->
  `ScannedItem`s (`Item` plus provider ids, album artists and ancestors,
  which `Item` does not hold yet): Jellyfin's `AggregateFolder`
  (`<data>/root`), `UserRootFolder` ("Media Folders", `root/default`) and
  the library's `CollectionFolder` (its row id, ADR 0014), then by library
  type movies with extras, series/seasons/episodes with series extras, or
  artist/album folders and tracks. Ids with `ItemId::from_key`, parent,
  top parent, series/season and owner links, media types, folder flags,
  file size/mtime, episode end numbers and air dates, track album and
  album artists from the folders; `assign_keys` sets sort names, user data
  keys and presentation keys over the whole set (series first).
- Differences: intermediate plain folders (collection folders such as
  `Marvel/`, non-season folders, disc folders) are not items, their
  contents hang off the nearest resolved container; extras have an owner
  and no parent. Root folders and folders without a file time take the
  build time; the scan run (P7.6d) keeps stored dates.
- `FolderTree::entry`/`file_data`; tests per library type; mutation-checked.

## P7.6c1: provider ids, values and people on items
- PLAN: P7.6c split into c1 (storage), c2 (NFOs on scan), c3 (probing and
  audio tags).
- jf-core `Item` gains `provider_ids`, `values` (`ItemValues`: genres,
  studios, tags, artists, album artists) and `people` (`ItemPerson`: id,
  name, kind, role, sort order); `person_id` is Jellyfin's by-name id of
  `<data>/metadata/People/<first letter or digit>/<name>`
  (`EnableNormalizedItemByNameIds`); `valid_file_name` moved to jf-core.
- jf-db `item_lists`: loaded with one query per table for any batch;
  saved in the `save_many` transaction with set-based statements: new
  `item_values` and `people` inserted once, links, credits and provider
  ids deleted/inserted/updated only where they differ (positions count
  within each list; duplicate and empty values dropped).
- `ScannedItem` keeps only the item and its ancestors.
- Tests: round trips, an unchanged resave writes no rows (xmin), targeted
  changes rewrite only their rows, person ids; mutation-checked.

## P7.6c2: NFOs on scan
- jf-library `metadata::item_metadata`/`set_item_metadata` map an `Item`
  to `ItemMetadata` and back (episode fields only on episodes, series
  fields only on series, album only on audio; people get `person_id`s).
  Not kept yet: trailer URLs, collection name, 3D format, people's image
  URLs (no item field).
- Builders record each item's NFO (`ScannedItem.nfo`: movie, series,
  season, episode, artist, album). `build::apply_local_metadata(items,
  stored, options)`: each item starts from the stored item's metadata when
  there is one, else from the build; its NFO is read (in parallel,
  bounded) only when the item is new or the NFO is newer than the stored
  refresh time, parsed by kind and merged with `metadata::apply_local_metadata`
  (locks and locked fields hold; NFO season numbers win), then
  `date_last_refreshed` is set; otherwise the stored refresh time is kept,
  so an unchanged rescan changes nothing. `assign_keys` runs after it.
- Tests (new movie, unchanged NFO not re-read, newer NFO around a lock,
  episode NFO numbers); mutation-checked.

## P7.6c3: probing on scan
- jf-library `build::probe_media(items, stored, ProbeOptions)`: audio and
  video items whose size and write time match the stored `FileData` keep
  the stored facts (no read); new and changed files are probed with
  jf-probe on blocking threads (bounded): run time, container, bit rate,
  first video stream's width and height. Tracks (not extras) get their
  embedded tags (`atl_track`, `read_audio_tags` with the library's tag
  options, `apply_audio_tags`): replace-all for new files, so tags beat
  folder names; scan rules for changed files.
- Left for later: media streams, chapters and attachments are not stored
  (Phase 10); files jf-probe cannot read natively (AVI, MPEG-TS, ASF, DTS
  extensions) get no facts until the ffprobe fallback exists; album and
  artist folders do not yet take names/artists from their tracks
  (Jellyfin's album/artist metadata from children).
- Tests with real fixtures (tags, video facts, unchanged and touched
  files, changed tracks, unreadable files); mutation-checked.

## P7.6d: scan run
- jf-library `scan::scan_library(database, library, ScanSettings, progress)`
  -> `ScanReport` (items, rows written, removed, unmatched movies/series
  without provider ids, unreadable media folders): walk every media
  folder, build, load the stored items (library's items plus any built
  ids), carry over what a scan does not decide (root folder dates, `data`,
  inherited ratings, unrated type, last-saved and media-added dates),
  local metadata, probes, keys, save parent first in batches of 2000
  (`save_many`, then `save_ancestors`), delete stored items no longer found
  (cascade takes children and extras) unless a media folder was
  unreadable. Progress 0-100 via callback.
- `scan::remove_deleted_libraries`: collection folders of libraries that
  no longer exist go, with everything below them.
- jf-db: `ItemRepository::delete_many`, `library_item_ids`,
  `collection_folder_ids`.
- Tests against a database: a full scan, an unchanged rescan writes no
  rows (xmin over items, files, ancestors, provider ids), vanished files
  removed, no removals with an offline folder, removed libraries;
  mutation-checked.

## P7.6e: scan benchmark
- jf-library `benches/library_scan.rs` (criterion 0.8.2, async tokio):
  creates its own database from `DATABASE_URL` (skipped without it), a
  synthetic movies/TV/music tree of 5000 items, and measures a first scan
  (database emptied before each, untimed) and an unchanged rescan
  (asserted to write no rows). On the 2-CPU dev container: first scan
  1.35 s, unchanged rescan 1.17 s. Numbers and notes in
  `docs/performance.md`.
- Installed: criterion 0.8.2 (dev-dependency, default features off,
  `async_tokio` + `cargo_bench_support`).

## P7.7a: scan coordinator
- PLAN: P7.7 split into a (scans on schedule and request) and b (file
  system monitor).
- jf-library `scan::ScanCoordinator`: one full scan at a time (removed
  libraries cleared, then every library scanned); requests are counted, a
  request made during a scan (or before the loop subscribed) is served by
  the next one; `scan_and_wait` waits for a scan that began after the
  request; `refresh_state` gives `Idle`/`Queued`/`Active(percent)`. Settings
  come from a `ScanConfigSource` read afresh per scan.
- jf-api: `AppState.scans` built from the live server configuration
  (sort settings, case options, `LibraryScanFanoutConcurrency` or the CPU
  count); `refreshLibrary` on add/remove/rename/add path/remove path starts
  a background scan; `VirtualFolderInfo` carries `RefreshStatus` and
  `RefreshProgress`; `POST /Library/Refresh` (`RequiresElevation`) scans
  and answers 204 when done, as Jellyfin awaits `ValidateMediaLibrary`.
- jf-server runs the loop under the task supervisor every 12 hours
  (Jellyfin's default trigger) and on request.
- Tests: coordinator end to end, refresh through HTTP; the request race
  was found by the test hanging and is fixed.

## P7.7b: library monitor
- jf-library `scan::run_library_monitor(database, scans, MonitorSettings,
  shutdown)` (Jellyfin's `LibraryMonitor`): notify 9 (inotify on Linux,
  `tokio` feature) watches the media folders of libraries with
  `EnableRealtimeMonitor`, recursively; the list follows library changes
  (re-read every minute in the server). Events other than reads, on paths
  the built-in ignore patterns do not skip, start or extend a quiet period
  of `LibraryMonitorDelay` (60 s default, read live); when it ends a
  rescan is requested from the `ScanCoordinator`. The incremental scan
  re-reads only changed NFOs and re-probes only changed media, which is
  what a sidecar change needs (PLAN P7.7).
- jf-server runs the monitor beside the scan loop (jf-server now depends
  on jf-library).
- Tests: a monitored library scans a new movie without a request; an
  unmonitored one does not; mutation-checked.
- Installed: notify 9.0.0 (CC0-1.0).

## P8.1a: item query restrictions and /Items filters
- PLAN P8.1 split into a–d (query, parental ratings, endpoints, resume and
  user data).
- jf-db `ContentRestrictions` (`ItemQuery::restrictions`, built by
  `for_user` from `UserDetails`): enabled libraries unless
  `EnableAllFolders`, maximum parental rating with sub-score, blocked
  unrated kinds (never `Other`), blocked and allowed tags matched on the
  item or its series. Libraries limit queries strictly only when no
  parent and no ids are given, as Jellyfin's `AddUserToQuery`; otherwise
  items of other libraries are dropped (ADR 0015).
- New filters: `ValueFilters` (genre/studio/tag names as clean values,
  genre/studio/artist/album-artist/contributing/excluded artist ids via
  the referenced item's clean name, album ids, person ids, name and
  kinds), `RatingFilters` (community, critic, official, has official or
  parental rating, min/max parental score), `PresenceFilters` (overview,
  Imdb/Tmdb/Tvdb ids, trailers incl. remote, special features, theme
  song/video), likes and favourite-or-liked (rating ≥ 6.5), locked,
  series status, unaired, date last saved, sort-name ranges.
- ADR 0015: restrictions always apply; Jellyfin's filter bugs (likes,
  extras, `personTypes`, `maxOfficialRating` overriding the user's limit)
  fixed without changing the wire shape.
- Migration 0010: `item_values.clean_value` (filled on save).
- `item_query.rs` split into `sort_spec.rs`, `name_filters.rs` and the
  filter modules.
- Tests: `tests/item_query_filters.rs` (11), mutation-checked.

## P8.1b: parental ratings
- jf-core `parental_rating::score` (Jellyfin `GetRatingScore`): unrated
  words, plain ages, "Rated" prefixes, the given or server country's
  system, then the US system, then every system in Jellyfin's dictionary
  order, then "Country: rating" and "DE-18" splits;
  `parental_rating::unrated_kind` (`GetBlockUnratedType` for library
  items); `localization::find_language` (`FindLanguageInfo`).
  `localization::rating_system` takes the last of duplicate systems.
- jf-library `build::assign_parental_ratings`, run in every scan after
  probing: inherited parental score from the first custom, else official,
  rating up the display-parent chain, scored in the server's
  `MetadataCountryCode` system; `unrated_type` for every item. The scan no
  longer carries these over from the stored item. `ScanSettings` and
  `ScanConfig` gain `metadata_country_code`.
- Tests: the C# `GetRatingLevel_*` and `GetRatingScore_*` cases, lookup
  order, inheritance, a scan storing and rescoring an NFO rating.
  Mutation-checked; equivalent mutants: the "Rated :" prefix (the ":" rule
  gives the same score), the empty right part after ":" (the "-" rule then
  also fails), first vs last `gb` system (identical).

## P8.1c: GET /Items and GET /Users/{userId}/Items
- jf-api `items_routes` (`ITEMS_ROUTES`; the obsolete `/Users/{userId}/Items` in `HIDDEN_ITEMS_ROUTES`, outside the spec): `GetItems` — user resolution
  (`GetUserId`, 403/404/400), parent resolution (BoxSet-only drops the
  parent, unknown parent 400, user root or root by default), library
  visibility (401 text), the unfiltered library listing of the user root,
  descendants/children queries, request order for `ids`; `QueryResult`
  start index and total as Jellyfin.
- `ItemsRequest` reads every `GetItems` parameter into an `ItemQuery`
  (filters list, `GetOrderBy`, location types, rating scores, the albums
  by artist default sort); `DtoOptions` (fields, images, user data,
  `AddClientFields`); `item_dto::base_item_dto` the always-present DTO
  fields; `item_list` lookups and DTO lists (collection types from the
  library rows).
- jf-db: `ItemQuery::restrictions` is optional (`None` for API keys); a
  user query over everything keeps only items inside the user's
  libraries (no libraries themselves, roots, by-name items or extras, as
  Jellyfin's top parents). `ValueFilters` gains artist and album names.
  New sort keys per `OrderMapper` (album, artist, album artist, studio,
  video bitrate, unplayed; official rating by score; premiere date with
  the production year fallback; others by sort name).
- Tests: `jf-api/tests/items_routes.rs` (5, through `api_router`),
  request parsing and DTO unit tests, sort keys; mutation-checked.

## P8.1d: resume items and item user data
- jf-core `UserItemData` (Jellyfin's per-key play state) with
  `UserRating` (0-10, `RatingOutOfRange`); `likes()` is derived from the
  rating (>= 6.5) and `set_likes` sets 10 or 1, as Jellyfin does.
- jf-db `UserDataRepository` (`Database::user_data()`): `get` and `save`
  of one `(user, data_key)` row; saving stores the derived `likes` and
  clears `retention_date`. `ItemQuery::ancestor_ids` (`AncestorIds`).
  Fix: `limit=0` now returns the total count (it reported 0).
- jf-api `resume_routes` (`GET /UserItems/Resume`, hidden
  `/Users/{userId}/Items/Resume`): started, non-virtual items, latest
  played first, under the parent or the user's libraries minus
  `LatestItemExcludes`; `excludeActiveSessions` skips what the user's
  sessions are playing. `item_user_data_routes` (GET/POST
  `/UserItems/{itemId}/UserData` and the hidden `/Users/...` forms):
  `GetUserId`, `AssertCanUpdateUser` with preference access (403 text),
  `GetItemById(id, user)` (404); updates apply each sent value, a rating
  beats a like, an out-of-range rating is 400.
  `user_data_dto::user_data_dto` builds `UserItemDataDto`: the played
  share for non-folders with a runtime; series, seasons and plain folders
  count their unplayed, visible, non-virtual items and are played when
  none are left. `user_checks::request_user_id`,
  `item_list::visible`/`visible_item` are shared.
- Tests: 4 API tests (updates, resume order and paging, excluded
  libraries, errors, series counts), repository and unit tests;
  mutation-checked (10 mutants, all caught).

## P8.2a1: DTO fields from the item
- PLAN: P8.2 split into a-d, P8.2a into a1-a3.
- jf-core: `genre_id`, `music_genre_id`, `studio_id` (by-name ids under
  `<data>/metadata/<folder>/<name>`), `replace_sub_path`
  (`TryReplaceSubPath`, separators taken from the substituted folder).
- jf-api `dto_fields::add_item_fields` (called by `base_item_dto`; the
  context's `FieldSettings` carries the data folder, by-name id case and
  `PathSubstitutions`): Settings, DateCreated, DisplayPreferencesId,
  Overview, OriginalTitle, ParentId (display parent), Path, SortName,
  CustomRating, Taglines, People (Jellyfin's order), Studios, Tags,
  Genres/GenreItems, ProviderIds, ProductionLocations, Width, Height,
  IsHD, EnableMediaSourceDisplay; episode index end and special episode
  numbers, series and season ids, series air days/time/status/display
  order, artists and album artist, video type and extra type.
- Tests: unit tests per field group, `requested_fields_come_through`
  through `/Items`; mutation-checked (13 mutants, all caught after
  strengthening the episode and tagline tests).

## P8.2a2: DTO fields from related items
- jf-db `item_relations`: `ItemRepository::extra_counts` (extras per
  owner and kind) and `artists_named` (exact-name `MusicArtist` lookup,
  `FindArtists`).
- jf-api `RelatedItems::load` (one `get_many` for the page's series,
  seasons and song parents, one artist lookup, one extras count; each
  only when needed) and `add_fields`: series and season names (from the
  linked items; the unused `items.series_name`/`season_name` columns stay
  empty), `SeriesStudio`, `AlbumId`, `ArtistItems`, `AlbumArtists`,
  `SpecialFeatureCount`, `LocalTrailerCount`. `DtoContext` carries the
  page's `RelatedItems`.
- Tests: repository tests, a unit test for songs, an API test with a
  series, seasons, a loose episode and extras; mutation-checked (one
  survivor: which artist item wins when two share a name, arbitrary in
  Jellyfin too).

## P8.2a3: per-user DTO parts
- jf-db: `UserDataRepository::get_many`; `ItemRepository::
  descendant_counts` (per folder: matching descendants and the user's
  unplayed ones, one grouped query reusing `ItemQuery`'s filters) and
  `child_counts` (per parent); grouped queries use the "under a parent"
  library scope. `UserDetails` derives `Default` (tests).
- jf-api `UserDataBatch` (replaces `user_data_dto`): loads a page's user
  data and folder counts once, and fills `UserData`,
  `RecursiveItemCount`, `ChildCount`, `PlayAccess`,
  `CumulativeRunTimeTicks`, `DateLastMediaAdded`; the user data
  endpoints use it too. `item_access`: `play_access`, `can_delete`,
  `can_download`. `item_dtos` takes the user; `DtoOptions` has a
  `Default`.
- Choice (ADR 0012): `ChildCount` of libraries and views is the real
  count, not Jellyfin's random 1-9.
- Tests: `list_dtos_carry_the_users_data_and_counts` (series, season,
  library, user root, movie; user data off; API key), access unit tests;
  mutation-checked (20 mutants, all caught after strengthening).

## P8.2b: UserLibraryController without Latest
- jf-api `user_library_routes`: 9 spec endpoints and their 9 obsolete
  `/Users/{userId}/...` forms, one handler per action; `UserItemTarget`
  extractor reads `userId`/`itemId` from the route or the query.
  `DtoOptions::all_fields` (`new DtoOptions()`); jf-model string enums
  gain `ALL`.
- jf-db `ItemRepository::extras(owner)` (by sort name); jf-core
  `ExtraType::is_special_feature` (`DisplayExtraTypes`), shared with the
  DTO counts.
- jf-api tests share `tests/common` (the fixture moved out of
  `items_routes.rs`); `tests/user_library_routes.rs` (4 tests);
  mutation-checked.

## P8.2c: latest items
- jf-api `latest_routes` (`GET /Items/Latest`, hidden
  `/Users/{userId}/Items/Latest`): parents, played filter, media types
  and kinds as `GetItemsForLatestItems`; the TV/music cutoff
  (`GetLatestItemList`); grouping into series/album containers
  (`LatestItemsIndexContainer`, containers loaded before grouping so
  songs outside albums stand alone); `ChildCount` per entry.
  `item_list::collection_types` shared.
- jf-db: `ItemQuery::min_date_created`; `ItemRepository::
  latest_groups_cutoff` with `LatestGroup` (series id / parent folder).
- Tests: `tests/latest_routes.rs` (movies and exclusions, episodes by
  series, a busy series, songs by album); mutation-checked (one
  equivalent survivor: the cutoff query's group order only changes how
  many extra items are fetched).

## P8.2d: user views
- jf-api `user_views_routes`: `GET /UserViews`, `/UserViews/
  GroupingOptions` and their `/Users/{userId}/...` forms (libraries,
  `MyMediaExcludes`, `OrderedViews`, eligible libraries by name).
  `user_checks::name_order` shared.
- Not yet (documented in wire-format.md): grouped folders, preset views,
  the folder view, channels and Live TV, which need `UserView` items.
- Tests: `tests/user_views_routes.rs`; `add_library`/`save_under` moved
  to `tests/common`. Mutation-checked (the final sort-name ordering is
  equivalent to the query's order for ASCII names).

## P8.3a: seasons and episodes
- PLAN: P8.3 split into a (seasons, episodes) and b (next up, upcoming).
- jf-api `tv_shows_routes`: `GET /Shows/{seriesId}/Seasons` and
  `/Episodes` (season by id or number, whole series with specials kept
  in their aired season, filters, adjacency, random order, paging).
  `episode_order`: `FilterEpisodesBySeason`, `AiredEpisodeOrderComparer`
  (a stable insertion sort, since the comparer is not a total order and
  Rust's sorts may panic on those), specials by sort name.
- Tests: `tests/tv_shows_routes.rs` (seasons incl. a missing one,
  episodes in aired order, errors), ordering unit tests;
  mutation-checked.

## P8.3b: next up and upcoming
- jf-api `next_up_routes` (`GET /Shows/NextUp`, `/Shows/Upcoming`) and
  `next_up` (`TVSeriesManager.GetNextUp`: last watched, next by
  season/number, specials in aired order, resumable and rewatching
  variants). `episode_order::sort_aired`.
- jf-db: `ItemQuery::parent_index_number_not`, `min_season_episode`
  (`SeasonEpisode`); `ItemRepository::recently_played_series`.
- Choice (ADR 0012): next up under a non-library parent works (Jellyfin
  finds nothing there).
- Tests: `tests/next_up_routes.rs` (4); mutation-checked (the specials
  season exclusion in the last/next queries is equivalent while the
  season/episode floor applies).

## P8.4a: by-name items
- PLAN: P8.4 split into a-e.
- jf-core `artist_id`, `by_name_path` (by-name ids now derive from it).
- jf-db `by_name_rows`: `ItemRepository::by_name_names` (genres split
  music/other, studios, artists, people in use) and `by_name_items`.
- jf-library `scan::refresh_by_name_items` (`ByNameSettings`,
  `ByNameReport`), run by `ScanCoordinator` after every full scan:
  creates missing Genre, MusicGenre, Studio, Person and by-name
  MusicArtist items (sort names, keys, metadata paths), deletes unused
  unlocked ones, never rewrites existing ones.
- Tests: unit test of the wanted set, `tests/by_name_refresh.rs`
  (creation, no writes on a second run via `xmin`, removal, locks);
  mutation-checked.

## P8.4b: genres, music genres, studios, people
- jf-db: `ItemQuery::used_by` (`UsedBy`: by-name items whose clean name
  matching items use as given value kinds), `ItemRepository::
  value_counts` (`ValueCount`), `people_names` (`PeopleQuery`).
- jf-api `by_name_routes`: `/Genres`, `/MusicGenres`, `/Studios`,
  `/Persons` and their `/{name}` items (8 endpoints); slug lookups; per
  entry counts and real totals (ADR 0012 corrections, documented).
- Tests: `tests/by_name_routes.rs` (4); mutation-checked.

## P8.4c: artists
- jf-api `by_name_routes`: `/Artists`, `/Artists/AlbumArtists`,
  `/Artists/{name}` (`ListKind::Artists`/`AlbumArtists` with media types,
  user data and the outer artist filters; folder artists first by name).
  `items_request::value_filters`/`rating_filters` shared.
- Tests: `artists_and_album_artists`; mutation-checked.

## P8.4d: years
- jf-core `year_id`, `by_name_path` knows `Year`. jf-db
  `ItemRepository::production_years`.
- jf-api `years_routes`: `/Years`, `/Years/{year}` (Year items stored or
  unsaved; year totals, documented correction).
- Tests: `tests/years_routes.rs`; mutation-checked (the user-root vs
  root default is equivalent under library restrictions).

## P8.4e: filters
- jf-db: `ItemRepository::distinct_values` (values of one kind used by
  matching items) and `official_ratings`.
- jf-api `filters_routes`: `/Items/Filters` (years, genres, tags, ratings
  of the items below a folder) and `/Items/Filters2` (genre items via
  `ItemQuery::used_by`). P8.4 is done.
- Tests: `tests/filters_routes.rs`, a unit test of the distinct-name
  rule; mutation-checked (a non-folder parent is equivalent to an empty
  folder: a movie has no descendants).

## P8.5a: search hints
- PLAN: P8.5 split into a (search), b (suggestions, trailers,
  recommendations), c (instant mix).
- jf-db: `ItemQuery::include_by_name` (`LibraryScope::InsideOrByName`,
  Jellyfin's `IncludeItemsByName`).
- jf-api `search_routes` (`GET /Search/Hints`: `SearchEngine` kinds,
  artist search via `used_by`, hints with series/album/artist data);
  `RelatedItems::item`.
- Tests: `tests/search_routes.rs`; mutation-checked.

## P8.5b: trailers, suggestions, movie recommendations
- jf-api: `GET /Trailers` (`items_routes::TRAILERS_ROUTES`),
  `suggestions_routes` (`/Items/Suggestions`, hidden
  `/Users/{userId}/Suggestions`; the caller's restrictions apply without
  `userId`, ADR 0012), `movies_routes` (`/Movies/Recommendations`: four
  lazy sources taken in Jellyfin's turns, rows sorted by kind).
- Tests: `tests/discovery_routes.rs` (4); mutation-checked (a director
  source that also lists actors is equivalent: their rows need
  directing credits).

## P8.5c: instant mix
- jf-api `instant_mix_routes`: the 8 `InstantMixController` routes, one
  mix by item kind (`MusicManager.GetInstantMixFromItem`); genre-less
  items keep Jellyfin's unfiltered random mix.
- Tests: `tests/instant_mix_routes.rs` (3); mutation-checked. P8.5 is done.

## P8.6a: played and unplayed marks
- PLAN: P8.6 split into a (played marks), b (display preferences),
  c (playback reports' user data; sessions stay in P14.2).
- jf-db `UserDataRepository::mark_played`/`mark_unplayed` (one statement
  for any number of keys).
- jf-api `played_items_routes` (`/UserPlayedItems/{itemId}`, hidden
  `/Users/{userId}/PlayedItems/{itemId}`); folders mark the items below.
- Tests: `tests/played_items_routes.rs` (3), a unit test of the unaired
  rule; mutation-checked.

## P8.6b: display preferences
- jf-core `DisplayPreferences` (with `IndexingKind`, `ChromecastVersion`,
  `HomeSectionType`, `ViewType`, `ScrollDirection`, `SortOrder`,
  `parse_enum` for `Enum.TryParse`), `dotnet_text::parse_bool`.
- jf-db migration 0011 (`display_preferences`, one row per user, id and
  client), `DisplayPreferencesRepository`.
- jf-api `display_preferences_routes` (`GET`/`POST
  /DisplayPreferences/{id}`); nothing written on `GET`, nothing stored
  for API keys or unknown users.
- Tests: `tests/display_preferences_routes.rs` (3), unit tests of the
  update and DTO rules; mutation-checked.

## P8.6c: playback reports (user data)
- jf-core `ResumeSettings::update_play_state` (`UpdatePlayState`),
  `Item::supports_played_status`/`supports_position_resume`.
- jf-api `playback_report_routes`: `/Sessions/Playing`,
  `/Progress`, `/Stopped`, `/Ping`, `/PlayingItems/{itemId}`
  (start, progress, stop) and the hidden `/Users/{userId}/...` forms;
  only the user data side (sessions in P14.2). P8.6 is done.
- Tests: `tests/playback_report_routes.rs` (3), unit tests of the
  report and resume rules; mutation-checked.

## P8.7a: playlist and collection storage
- PLAN: P8.7 split into a (storage), b (playlists), c (playlist items),
  d (collections), e (linked children elsewhere).
- ADR 0016: playlists and collections live in rows, not XML files; ids
  from Jellyfin's paths.
- jf-db migration 0012 (`linked_children`, `playlist_access`,
  `playlist_shares`), `LinkedChildRepository`, `PlaylistAccessRepository`;
  jf-core `PlaylistAccess`, `PlaylistShare`.
- Tests: `jf-db/tests/linked_children.rs` (2), a unit test of playlist
  visibility; mutation-checked.

## P8.7b: playlists
- jf-api `playlist_routes` (create, get, update, share list, share
  get/set/remove; the playlists folder item made on first use) and
  `playlist_items` (expanding artists, genres and folders, media type
  inference, appending without repeats).
- Corrections (ADR 0012): sharing with a user who can't see the
  playlist yet works; unknown share users are dropped or 400; no name
  is 400.
- Tests: `tests/playlist_routes.rs` (4); mutation-checked (the item
  kind check was redundant: only playlists have access rows).

## P8.7c: playlist items
- jf-api `playlist_item_routes` (list with `PlaylistItemId`, add,
  remove, move with Jellyfin's index rules); another user's view needs
  an administrator (ADR 0012).
- Tests: `tests/playlist_item_routes.rs` (2), unit tests of moves;
  mutation-checked (appending for indexes at the end is equivalent to
  inserting there).

## P8.7d: collections
- jf-library `collections_library` (the Collections library as a row
  with its folder items, `VirtualFolders::insert` without folder
  checks); scans skip boxsets libraries' folders and never remove
  `BoxSet` items.
- jf-api `collection_routes` (create, add, remove); ids checked before
  anything is made, a same-name collection gets the items (ADR 0012).
- PLAN: collection browsing and visibility moved to P8.7e.
- Tests: `jf-api/tests/collection_routes.rs` (2),
  `jf-library/tests/collections_library.rs`; mutation-checked (skipping
  repeats before `set_children` is equivalent: it keeps the first).

## P8.7e1: playlists and collections in item lists
- PLAN: P8.7e split into e1 (visibility, listing), e2 (playlists view,
  counts, played state and marks), e3 (`collapseBoxSetItems`, ratings).
- jf-db `ContentRestrictions::user_id` and the playlist (sharing) and
  collection (an item in the user's libraries) conditions on every user
  query; before this a private playlist was readable by id by anyone.
- jf-api `/Items?parentId=` a playlist or collection lists its linked
  items (playlist order, premiere date).
- Tests: `tests/linked_items.rs` (3); mutation-checked (the playable-only
  filter is equivalent today: adding never stores folders).

## P8.7e2: playlists view, counts, played state
- jf-db `ItemRepository::linked_counts`; jf-api `UserDataBatch` counts
  playlists' and collections' linked items, `item_dto::client_type`
  (`ManualPlaylistsFolder`), the playlists view in `/UserViews`, played
  marks over linked items.
- Tests: `tests/linked_items.rs` (now 5); mutation-checked.

## P8.7e3: collapsing into collections, collection ratings
- jf-api `/Items` `collapseBoxSetItems` post-filter (`collapsed_kinds`,
  `allows_collapsing`, `collapsed_page`), jf-db
  `LinkedChildRepository::links`; collections take their items' least
  restrictive rating when items are added. The test fixture exposes the
  config store. P8.7 is done.
- Tests: `tests/linked_items.rs` (6), `tests/collection_routes.rs` (3);
  mutation-checked.

## P8.x1: statement counts for list endpoints
- PLAN: P8.x split into x1 (query counts) and x2 (EXPLAIN review).
- jf-api tests: `common/query_counter.rs` (counting `sqlx::query`
  events; `tracing-subscriber` as a dev-dependency) and
  `query_counts.rs` (16 list requests run the same statements after the
  library doubles).
- jf-api `next_up`: two statements for any number of series (was about
  19 per series), selection in memory with the old SQL orders; unit
  tests; mutation-checked.

## P8.x2: query plan review
- jf-db `ItemRepository::explain`, `explain_descendant_counts` (the real
  SQL under `EXPLAIN (ANALYZE, BUFFERS)`); `tests/explain_review.rs`
  (ignored) builds a 5000-item library and prints the plans.
- Findings in `docs/performance.md`: all reviewed queries run in a few
  milliseconds with the expected indexes; no index changes. Phase 8 is
  done.

## Decision: no multiple versions (ADR 0017)
- The user dropped multiple versions and multi-part videos altogether
  (*arr keeps one file per item; transcoding covers lower qualities).
  ADR 0017 fixes how the version endpoints and DTO fields answer; PLAN
  P10.3 implements them.

## P9.1a: scans store local artwork
- PLAN: P9.1 split into a (store local artwork), b (DTO image fields),
  c (embedded cover art), d (NFO image URLs).
- jf-core `ItemImage`, `Item::images`; jf-db `item_images` load and save
  with the other item lists (only changed rows written).
- jf-library `build::artwork` (P6.5's finders on the walked folders)
  for movies (own or mixed folder), series, seasons (series folder
  names first), episodes (beside them and `metadata/`), artists and
  albums; the walk lists `extrafanart/` and `metadata/` (still ignored
  by the resolvers) and keeps file times to microseconds; scans keep an
  unchanged file's size and blurhash.
- Tests: `jf-db/tests/item_writes.rs`, `jf-library/tests/library_items.rs`,
  `library_scan.rs` (unchanged artwork writes nothing); mutation-checked.

## P9.1b: image fields in item DTOs
- jf-core `dotnet_date::ticks`; jf-db `ItemRepository::ancestors_of`.
- jf-api `image_tags` (`image_tag`, own, series/album and inherited
  image fields); `RelatedItems` loads the page's ancestors and owners
  when images are on (one more query, still constant) and gives each
  item's display parent.
- Tests: `tests/image_fields.rs` (4); mutation-checked (Jellyfin's
  "continue past a series" never takes effect: simplified to an early
  return).

## P9.1c: embedded cover art of tracks
- jf-probe `ProbeResult::pictures` (`EmbeddedPicture`, not serialized):
  the bytes of attached pictures in FLAC, MP3, Ogg and MP4, identical to
  ffmpeg `-c copy` on the fixtures; Matroska and WAV report none yet.
- jf-library `build::audio_cover::AudioCover` (Jellyfin's
  `AudioImageProvider`): front, then cover, then the first picture;
  `<cache>/extracted-audio-images/<c>/<md5(album-album artist) or id>.jpg`,
  written once on a blocking thread; scans pass `cache_dir`
  (`ScanSettings`, `ScanConfig`, `ProbeOptions`). Unchanged tracks keep
  their cover; a reprobed track's replaces it.
- PLAN: P9.1e added (video embedded images); P9.3 notes missing files.
- Tests: unit tests in `audio_cover`, `jf-probe/tests/embedded_pictures.rs`,
  `jf-library/tests/library_scan.rs`; mutation-checked (the "no own
  primary" condition was always true: removed).

## P9.1d: NFO images on scans
- jf-core `ImageSource` (Folder, Embedded, Nfo) on `ItemImage`;
  migration 0013 adds `item_images.source`.
- jf-library `build::apply_nfo_artwork`: a read NFO's `<thumb>` images
  replace its earlier ones, only for kinds without folder artwork (folder
  files always win; Jellyfin lets a local NFO path win until the next
  refresh). URLs are stored as the path, dated by the scan that first saw
  them (the date goes into the image tag); local paths must be existing
  files. Scans carry `Embedded`/`Nfo` images over until their source is
  read again; reprobes replace only `Embedded` ones.
- PLAN: fetching NFO URLs on first use moves to P9.3.
- Tests: `jf-library/tests/library_scan.rs`, unit tests in
  `nfo_artwork`, `jf-db/tests/item_writes.rs`; mutation-checked (the
  carry-over's folder-source check was implied: simplified).

## P9.1e: pictures embedded in videos
- jf-probe reads Matroska image attachments whole (up to 32 MiB) and
  returns their bytes in `ProbeResult::pictures` (identical to ffmpeg
  `-c copy` on `image_attachments.mka`).
- jf-library `build::extracted_image::ExtractedImage` (shared by audio
  and video; album covers written once, a video's own replaced on
  reprobe) and `build::video_images` (Jellyfin's `EmbeddedImageProvider`
  names per kind, the first picture as a fallback primary, episodes a
  primary only; file names matched as well as comments, an ADR 0012
  correction since ffprobe hides Matroska covers' names from Jellyfin).
  Pictures are copied, not re-encoded as Jellyfin does.
  Files: `<cache>/extracted-video-images/<id>/<kind>.<ext>`.
- Tests: unit tests in `video_images`, `extracted_image`;
  `jf-probe/tests/embedded_pictures.rs`, `library_scan.rs`;
  mutation-checked. P9.1 is done.

## P9.2a: image sizes and blurhashes
- PLAN: P9.2 split into a (facts on scans), b (processing and cache),
  c (JPEG XL, was P9.2b).
- Added `image` 0.25.10 (MIT/Apache; bmp, gif, ico, jpeg, png, tiff,
  webp decoders) to jf-images.
- jf-images `blurhash::encode` (matches woltapp's C encoder on test
  patterns) and `ImageFacts::read` (content-sniffed decode, EXIF
  orientation applied, Jellyfin's component counts, 128 px sample).
- jf-library `build::read_image_facts` after probing: local images
  without a blurhash, in parallel on blocking threads; failures store
  size 0 and an empty blurhash (not retried while unchanged).
- jf-api `PrimaryImageAspectRatio` (own image, kind defaults, the series'
  ratio for episodes and seasons without a primary).
- Tests: `jf-images/tests/{blurhash,image_facts}.rs`, `library_scan.rs`,
  `jf-api/tests/image_fields.rs`; mutation-checked.

## P9.2b1: image processing and cache
- PLAN: P9.2b split into b1 (sizes, formats, encoding, cache) and b2
  (overlays).
- Added `fast_image_resize` 6.2.0 (MIT/Apache, Lanczos3 with alpha
  handling) and `libwebp-sys` 0.14.5 (MIT; builds libwebp with the C
  compiler) for lossy WebP; the FFI sits in `jf_images::webp_encoder`, the
  one module allowed `unsafe`.
- jf-images `SizeRequest::target` (`DrawingUtils.Resize`/`ResizeFill`,
  .NET rounding), `OutputFormat::choose` (`GetOutputFormat`),
  `ProcessingOptions` (`HasDefaultOptions`, cache names),
  `ImageProcessor::process` (original for GIFs, plain requests and
  failures; otherwise decoded with EXIF orientation, resized, encoded and
  cached under `<cache>/images/resized-images/<c>/<md5>.<ext>`).
  Jellyfin's slight sharpening after downscaling is not copied (Lanczos3
  needs none).
- Tests: unit tests in each module, `jf-images/tests/image_processor.rs`;
  mutation-checked.

## P9.2b2: image overlays
- jf-images `Overlays` (Jellyfin's `EncodeImage` canvas): background
  colour (`SKColor.Parse` forms; an invalid one sends the original),
  blur (`image::imageops::fast_blur`), foreground layer (black at
  1 - opacity, 0.4 when unparsable), the played bar and the unplayed
  badge, drawn with own anti-aliased shapes; the count's digits are
  seven-segment strokes (no font needed). Overlays disable
  keep-the-original and join the cache name (`,u=` for the count where
  Jellyfin reuses `,p=`).
- Tests: `overlay` unit tests, `image_processor.rs`; mutation-checked
  (the percent clamp was redundant with clipping: removed).

## P9.2c: JPEG XL output
- Added `jpegxl-rs` 0.17.0 (GPL-3.0-or-later bindings, libjxl 0.13
  vendored, needs cmake and a C++ compiler) and `jxl-encoder` 0.3.4
  (AGPL-3.0, features std + jpeg-reencoding), both optional in jf-images;
  jf-server features `jxl-libjxl` (default) and `jxl-rust`. `deny.toml`
  allows AGPL-3.0 for jxl-encoder, jxl-encoder-simd and zenjpeg only.
- Checked once with a scratch crate: both backends' JPEG recompression
  rebuilds the original JPEG bit for bit through libjxl's decoder (333x217
  test JPEG: 23683 bytes to 7488 with libjxl, 8858 with jxl-encoder).
- jf-images `JxlEncoder` (pixels at libjxl's quality-to-distance mapping,
  lossless at quality 100; JPEG recompression), `jxl_encoder()` for the
  compiled backend, `OutputFormat::Jxl` (chosen first when the client
  lists it and the build has a backend; disables keep-the-original), and
  lossless recompression of JPEGs served at their own size without
  overlays (pixels otherwise, also when recompression fails).
- `scripts/check-jxl-variants`; tests per variant in
  `tests/image_processor.rs` (libjxl: bit-exact reconstruction);
  mutation-checked. P9.2 is done.

## P9.3a: item image routes
- PLAN: P9.3 split into a (routes for local files) and b (NFO URLs).
- jf-api `image_routes` (`GET /Items/{itemId}/Images`, and `GET`/`HEAD`
  of `/Items/{itemId}/Images/{imageType}`, `.../{imageIndex}` and the
  legacy path form), `image_request` (`GetImageInternal`'s parameter
  rules, `GetOutputFormats` with JPEG XL by `Accept`), `ImageService` in
  `AppState` (jf-images on blocking threads behind a semaphore), and
  Jellyfin's response headers and 304 case (docs/wire-format.md, "Item
  images").
- Tests: `jf-api/tests/image_routes.rs`, unit tests in `image_request`;
  mutation-checked (axum already drops `HEAD` bodies: the own check was
  removed; image list facts no longer limited to files).

## P9.3b: NFO image URLs fetched on first request
- Added `reqwest` 0.13.5 (rustls without a bundled provider; http2) and
  `rustls` 0.23 (ring, as sqlx) to jf-providers; the ring provider is
  installed process-wide when the fetcher is built.
- `deny.toml`: CDLA-Permissive-2.0 allowed for `webpki-root-certs` only
  (Mozilla root certificates as data, a rustls-platform-verifier
  dependency not built for Linux).
- jf-providers `RemoteImageFetcher` (`ConvertImageToLocal`: `|`-separated
  URLs in turn, 404/403 move on, all gone is `FetchError::Gone`; the
  content must decode as an image; `<cache>/remote-images/<c>/<md5>.<ext>`
  by content), jf-db `ItemRepository::save_images`, jf-api `AppState`
  `remote_images` and `image_routes::local_copy` (cached copy, else fetch;
  facts stored, gone images removed); the image list sizes cached copies.
- Tests: `jf-providers/tests/remote_image_fetcher.rs` and
  `jf-api/tests/image_routes.rs` against local HTTP servers;
  mutation-checked. P9.3 is done.

## P9.4a: user images
- PLAN: P9.4 split into a (user images), b (by-name images), c (item
  image upload/delete/reindex), d (splashscreen).
- Added `base64` 0.22.1 (MIT/Apache) to jf-api.
- jf-db `UserDetails::profile_image_modified`,
  `UserRepository::set_profile_image`; jf-api `user_image_routes`
  (`/UserImage` GET/HEAD/POST/DELETE and the hidden `/Users/{userId}/
  Images/...` forms), `image_routes::send_image` shared with item images,
  `user_dto::profile_image_tag`.
- Tests: `jf-api/tests/user_image_routes.rs`; mutation-checked.

## P9.4b1: by-name image routes
- PLAN: P9.4b split into b1 (routes) and b2 (people's photos from NFOs).
- jf-api `by_name_image_routes` (18 GET/HEAD rows), `by_name_routes::
  find_by_name` (shared with the by-name item routes), `image_routes::
  serve_item` (shared serving from a found item).
- Tests: `jf-api/tests/image_routes.rs` (`by_name_images`).

## P9.4b2: people's photos
- Migration 0014 `item_people.image_url`; jf-core `ItemPerson::image_url`
  (NFO actor `<thumb>`, kept through merges); jf-db saves/loads it
  (`people_columns` split out) and `set_missing_person_photos` (one
  statement: the first credit URL becomes the primary image, source Nfo,
  of person items without one); the by-name refresh runs it
  (`ByNameReport::person_photos`).
- jf-api: `RelatedItems` loads the credited people's items with
  `fields=People`; `image_tags::add_people_images` (`AttachPeople`'s tags
  and blurhash copies).
- Tests: `by_name_refresh.rs`, `library_scan.rs` (actor thumb reaches the
  credit), `image_fields.rs` (`people_photos`); mutation-checked.

## P9.4c1: item image uploads
- ADR 0018 (image edits never touch media folders); PLAN P9.4c split into
  c1 (uploads) and c2 (hidden images, reindex).
- Migration 0015 adds the `Uploaded` image source; jf-core
  `ImageType::allows_multiple`; scans keep uploads and let a singular
  upload win over folder, NFO and embedded images of its kind
  (`library_scan::keep_images`; probing adds no extracted picture of a
  kind already present).
- jf-api `item_image_edit_routes` (`POST`/`DELETE /Items/{itemId}/
  Images/{imageType}[/{imageIndex}]`), `image_upload` (base64 and content
  type helpers shared with user images).
- Tests: `image_routes.rs` (`uploads_and_deletes`), `library_scan.rs`
  (`uploads_outlive_scans_and_win_over_folder_artwork`); mutation-checked.

## P9.4c2: hidden images and reindexing
- Migration 0016 `hidden_images`; jf-core `HiddenImage`,
  `Item::hidden_images` (loaded and saved with the images); scans carry
  the list and drop hidden images whichever step found them
  (`library_scan::drop_hidden_images`).
- jf-api: deleting folder, NFO or embedded artwork hides it (file kept);
  `POST .../{imageIndex}/Index?newIndex=` swaps list images in the stored
  order.
- Tests: `image_routes.rs`, `library_scan.rs`; mutation-checked.

## P9.4d: splashscreen
- jf-api `splashscreen_routes` (`GET`/`POST`/`DELETE
  /Branding/Splashscreen`); `ImageCallRef::dlna_headers`; images without
  a date use .NET's `DateTime.MinValue` for their headers.
- PLAN: drawing the splashscreen joins P14.3 (scheduled tasks).
- Tests: `image_routes.rs` (`the_splashscreen`). P9.4 and Phase 9 are
  done.

## ADR 0019: smarter playback decisions
- The user approved all eight proposed improvements over `StreamBuilder`
  and a safe retry: bolder decisions remembered per device; a client's
  retry (direct play off, `Failed`, or a stop near the start) gets the
  conservative decision. PLAN P10.6, notes in P11.1.

## P10.1: device profile checks
- jf-media `container_helper` (both `ContainerHelper` overloads and the
  codec-list form), `condition_processor` (`ConditionProcessor`: video,
  video audio, audio and image conditions with .NET parsing; Jellyfin's
  exceptions as `ConditionError`), `profile_matching` (direct play, codec,
  container and subtitle profile matching; `ProfileBitrates` defaults).
- jf-media `device_profile`: its own `DeviceProfile` model (profiles,
  conditions, wire-named enums parsed ignoring case), because the layer
  rules keep jf-model out of L3; jf-api converts the DTOs into it.
- jf-core `dotnet_text::parse_double`.
- Tests: unit tests in each module (Jellyfin's `ContainerHelperTests`
  cases included).

## P10.2a: decision model and audio decisions
- jf-media `media_source` (`MediaSource`, `MediaProtocol`: the parts of
  `MediaSourceInfo` decisions read, with `GetDefaultAudioStream`,
  `GetStreamCount`, `IsSecondaryAudio`), `media_options`
  (`MediaOptions`, `GetMaxBitrate` with the profile's default bitrates),
  `stream_info` (`StreamInfo` state and codec options, the `GetTarget*`
  option readers; the source's transcoding container and sub protocol
  come back as `source_transcoding` instead of mutating the source),
  `transcode_reasons` (`TranscodeReasons` flags with .NET names and
  `StreamBuilder`'s reason groups), `play_method`, `video_range`
  (`GetVideoColorRange`, `ReferenceFrameRate`).
- `stream_builder`: `StreamBuilder::optimal_audio_stream` over a
  `TranscoderSupport`, source ordering (`GetOptimalStream`), validation,
  container normalisation, transcoding profile options, failure reasons;
  `transcoding_conditions` (`ApplyTranscodingConditions`);
  `audio_decision` (direct play, direct stream, transcoding).
- Corrections: an audio file is never reported with
  `VideoCodecNotSupported`; checks with no effect in practice (HLS codec
  lists on a fresh source) are left out (docs/pitfalls.md).
- Fixed in P10.1's code: codec profiles match the source container with
  `ContainerHelper`'s string overload, as Jellyfin does.
- jf-core `MediaStream` gains `is_external` and `path`.
- Tests: unit tests per module; mutation-checked.

## P10.2b: subtitle decisions
- jf-media `subtitle_format` (`IsTextFormat`, `IsPgsFormat`,
  `IsTextSubtitleStream`, `IsPgsSubtitleStream`,
  `SupportsSubtitleConversionTo`) and `subtitle_decision`
  (`GetSubtitleProfile` as `subtitle_profile` with a `SubtitleTarget`,
  `IsSubtitleEmbedSupported`, `GetExternalSubtitleProfile`,
  `GetDefaultSubtitleStreamIndex`).
- `MediaSource` gains `is_infinite_stream` and `subtitle_scores` (the
  per-request `MediaStream.Score`).
- PLAN: subtitles (b) before the video decision (c), which uses them.
- Tests: unit tests; mutation-checked.

## P10.2c: video decisions
- jf-media `StreamBuilder::optimal_video_stream`: `video_decision`
  (`BuildVideoItem`, audio track candidates by `AudioIndexSource`),
  `video_direct_play` (`GetVideoDirectPlayProfile` with Jellyfin's
  ranking), `video_transcode` (`GetVideoTranscodeProfile`,
  `BuildStreamVideoItem`, `GetAudioBitrate`), `video_compatibility`
  (`CheckVideoConditions`, container, video codec and audio track
  checks).
- `MediaSource` gains `default_audio_index_source` and
  `use_most_compatible_transcoding_profile`; `StreamInfo` gains
  `source_container`, `capped_source_channels`, `is_direct_stream`,
  `target_audio_stream`, `target_audio_codec`.
- Tests: unit tests for the main paths; Jellyfin's `StreamBuilderTests`
  fixtures follow in P10.2d, and the mutation check of these modules
  runs with them.

## P10.2d: StreamBuilder fixtures
- `testdata/stream-builder`: Jellyfin's `StreamBuilderTests` fixtures
  (device profiles, media sources), copied unchanged, and `cases.txt`
  with the theories' `InlineData` rows.
- jf-api `device_profile_dto::to_media_profile` converts a client's
  `DeviceProfile` DTO into jf-media's model (enums by name); jf-api now
  depends on jf-media.
- `crates/jf-api/tests/stream_builder.rs` runs all 278 cases of
  `BuildVideoItemSimple`, `BuildVideoItemWithFirstExplicitStream` and
  `BuildVideoItemWithDirectPlayExplicitStreams` (decision checks; the URL
  checks come with `ToUrl` in P10.3). All pass.
- jf-media: `StreamInfo::target_video_stream`, `target_video_codec`;
  three equivalent branches dropped (direct play's sub protocol, the
  direct play/stream sort, `Drop` subtitles), documented in the code.
- Mutation check of the video modules with the fixtures and new unit
  tests: no survivors.
- docs/wire-format.md: JSON enum numbers are a known difference.

## P10.3a: stored streams, chapters and attachments
- jf-db `ItemMedia` and `ItemRepository::save_media` (replaces an item's
  `media_streams`, `chapters` and `attachments` rows; rows go in through
  `jsonb_populate_recordset`) and `media_of` (batch load by id).
- Migration 0017: `media_streams.color_range`, `level` as double
  precision, and the stored file dates cleared so every file is probed
  once more and gets its streams.
- jf-library: `ScannedItem::media` carries what a probe found; the scan
  saves it after the items. Unchanged files are not probed, so an
  unchanged rescan still writes nothing.
- jf-core `MediaStream.is_external`/`path` (P10.2a) are stored.
- Tests: jf-db round trip of every stream field, replacement and cascade;
  the scan test checks stored streams and the unchanged rescan.

## P10.3b1: media sources from the library
- jf-media `media_stream_selector` (`MediaStreamSelector`: default audio
  and subtitle streams for every `SubtitleMode`, stream scores; Jellyfin's
  `Always` mode scores only full subtitles, kept) and
  `static_media_source` (`GetVersionInfo` as `media_source` from a
  `SourceItem`, `GetPathProtocol`, `InferTotalBitrate`; `apply_user`:
  remembered tracks, language preferences through `FindLanguageInfo`,
  playback permissions).
- jf-core `FileData.has_subtitles` and `timestamp`, stored in
  `item_files` (migration 0018 also makes files probe once more); the
  DTO's `HasSubtitles` for videos.
- PLAN: P10.3b split into b1 and b2.
- Tests: unit tests for the selector and sources; probing and repository
  tests for the new file facts.

## P10.3b2: media source DTOs
- jf-api `media_source_dto` (`MediaSourceInfo`, `MediaStream`,
  `ChapterInfo` DTOs: name, ETag, placeholder type, video range, Dolby
  Vision title, spatial audio, text/external flags, scores),
  `stream_display_title` (`DisplayTitle`, `Localized*` labels,
  resolution text, codec friendly names), `media_batch` (`MediaBatch`:
  one query per page for the stored media, one for the user's track
  memory; `NormalizeMediaSourceContainers`), wired into `DtoContext`.
- jf-core localization: `localized_string` (Jellyfin's `Core/*.json`
  strings, imported as `strings.json` by `scripts/import-localization.py`)
  and `iso_639_2_t_from_b`; jf-db reads stream languages as ISO 639-2/T.
- docs/wire-format.md: "Media sources in item DTOs".
- Tests: unit tests (titles, DTOs, containers, selector and source
  cases), `crates/jf-api/tests/media_sources.rs`; mutation-checked (one
  equivalent survivor: `FirstToUpper` on a non-lowercase first letter).

## P10.3c: stream and subtitle URLs
- jf-media `stream_url`: `to_url` (`StreamInfo.ToUrl`: `/audio|videos/{id}/
  stream.{container}` or `master.m3u8`, parameters in Jellyfin's order,
  .NET's `True`/`False` where Jellyfin writes them) and
  `subtitle_profiles` (`GetSubtitleProfiles`, `SubtitleStreamInfo`:
  server subtitle URLs or a remote stream's own URL).
- `MediaSource` gains `etag` (set for library files by
  `jf_api::MediaBatch`, used by the DTO and the `Tag` parameter) and
  `live_stream_id`.
- The StreamBuilder fixture tests now make Jellyfin's URL checks
  (`ParseUri`): all 278 cases pass.
- Tests: exact URL strings and subtitle cases; mutation-checked.


## P10.3d: PlaybackInfo, live streams and the bitrate test
- jf-api `media_info_routes` (`MEDIA_INFO_ROUTES`): `GET`/`POST
  /Items/{itemId}/PlaybackInfo`, `POST /LiveStreams/Open|Close`,
  `GET /Playback/BitrateTest`.
- jf-api `playback_info` (`MediaInfoHelper`): `playback_info`
  (`GetPlaybackInfo`), `set_device_specific_data` (the request's
  switches, remote bitrate limit, the StreamBuilder decision written onto
  the source DTO: methods, transcoding URL, container, capped channels,
  subtitle delivery, default streams, attachment URLs) and
  `sort_media_sources`. The profile falls back to the one the device
  reported (`SessionRegistry::device_profile`).
- jf-media `assumed_encoders::AssumedEncoders`: jellyfin-ffmpeg's audio
  encoders until Phase 12 reports the installed ones.
- Corrections (docs/wire-format.md): the bitrate test sends exactly the
  asked size; live stream ids are unknown (404) as none can be open.
- Tests: `crates/jf-api/tests/media_info_routes.rs` (direct play,
  transcoding, switches, remote limits, rights, audio, live streams,
  bitrate test), sort unit test; mutation-checked.

## P10.3e: video version endpoints
- jf-api `video_version_routes` (ADR 0017): `GET /Videos/{itemId}/
  AdditionalParts` always empty, `DELETE /Videos/{itemId}/
  AlternateSources` a 204 no-op for videos, `POST /Videos/MergeVersions`
  refused with a 400 message.
- jf-core `ItemKind::is_video` (moved from `dto_fields`).
- `media_info_routes`: an unseen item is Jellyfin's `NotFound()`
  (ProblemDetails); missing users and unknown live streams go through the
  exception path (404 with its plain text).
- Tests: `crates/jf-api/tests/video_version_routes.rs`.

## P10.4a: MIME types and the static stream request
- jf-core `mime_types` (`MediaBrowser.Model.Net.MimeTypes`: Jellyfin's
  overrides, the package table, the `video/<extension>` catch-all,
  `to_extension`, `is_image`) over `mime_types_table`, generated by
  `scripts/gen-mime-types.py` from khellang/MimeTypes 2.5.2 (Apache-2.0,
  from mime-db). Some of its types are surprising and kept: `.mts` is
  `model/vnd.mts`, `.mp3` in the package is `audio/mp3` (Jellyfin
  overrides it to `audio/mpeg`).
- jf-api `StreamRequest` (route or query container with Jellyfin's
  validation, `static`, the legacy `Params` device/source/static values)
  and `static_stream` (`GetStreamingState` for static requests: item
  without a user check, source choice with Jellyfin's quirks, output
  container, content type); `playback_info::playback_media_sources`.
- Tests: unit tests; mutation-checked.

## P10.4b: static streams
- jf-api `file_response` (ASP.NET 9 `FileResultHelper`/`RangeHelper`,
  read from the aspnetcore release/9.0 sources: preconditions, single
  ranges, 416, `If-Range`, HEAD; streamed with `ReaderStream`) and
  `stream_routes` (`STREAM_ROUTES`: the eight GET/HEAD stream routes,
  static only). `static_stream::source_of` takes the visible item.
- ADR 0020 (stream routes require a token; the user was asked, this was
  the recommended default).
- matchit 0.8 takes `stream.{container}` beside `stream` (checked).
- Tests: `file_response` unit tests, `crates/jf-api/tests/stream_routes.rs`
  on real files; mutation-checked.

## P10.4c: universal audio, file and download
- jf-api `universal_audio_routes` (`GetUniversalAudioStream`: the query's
  device profile, the PlaybackInfo decision per source, static audio for
  direct play; transcodes wait for Phases 11 and 12) and
  `item_file_routes` (`GetFile`, `GetDownload` with the attachment name
  and symbolic links followed).
- `file_response::attachment` (ASP.NET `SetHttpFileName`, read from the
  release/9.0 `ContentDispositionHeaderValue`); `stream_routes::send_stream`
  shared with universal audio; `stream_request::check_container` for any
  parameter with Jellyfin's container regex.
- Not yet: the download activity entry (no activity log).
- Tests: `crates/jf-api/tests/media_file_routes.rs`; mutation-checked
  (two equivalent survivors: canonicalizing a path that is not a link,
  an audio codec profile without conditions).

## P10.5: stereo downmix preference
- jf-db migration 0019 (`stereo_downmix_devices`) and
  `StereoDownmixRepository`.
- jf-api: `ExtensionOptions` (`extensions.toml`, ADR 0005's switches),
  `RS_ROUTE_TABLES`/`rs_routes` (mounted with the API, outside the spec
  checks), `stereo_downmix_routes` (`GET`/`POST
  /rs/Playback/StereoDownmix`), `playback_info::wants_stereo_downmix` and
  `Caller::stereo_downmix` for PlaybackInfo and universal audio.
- jf-media `stereo_downmix::apply` (stereo-only profile conditions and
  channel caps).
- Correction: an empty audio candidate list falls back to the selected
  track (Jellyfin skips the audio checks); the fixtures still pass.
- Tests: jf-db `stereo_downmix`, jf-media unit tests,
  `crates/jf-api/tests/stereo_downmix_routes.rs` (routes, decisions,
  universal audio, the switch off).

## P10.6a: playback decision records
- PLAN splits P10.6 into a-f.
- jf-db migration 0020 (`playback_decisions`, pruned after 30 days on
  write) and `PlaybackDecisionRepository` (`record`, `list` with
  `DecisionFilter`).
- jf-api: `set_device_specific_data` returns a `DecisionOutcome`;
  `playback_info::decide_sources` (shared by PlaybackInfo and universal
  audio) stores them; `ExtensionOptions::decision_records`;
  `playback_decision_routes` (`GET /rs/Playback/Decisions`,
  administrators).
- Tests: jf-db `playback_decisions`,
  `crates/jf-api/tests/playback_decision_routes.rs`.

## P10.6b: compatible audio track layer
- jf-media `compatible_audio::better_track` (ADR 0019 item 1: a
  same-language track that plays directly when only the audio holds the
  faithful decision back; trial decisions with the track set).
- jf-api `playback_info::apply_layers` (stereo downmix and this layer,
  recorded in `DecisionOutcome.layers`), `ExtensionOptions::
  compatible_audio_track`.
- Tests: jf-media unit tests, `crates/jf-api/tests/compatible_audio_track.rs`;
  mutation-checked (three equivalent survivors: guards that only skip
  trials a failing decision would reject anyway).

## P10.6c: safe retry
- jf-db migration 0021 (`playback_decisions.bolder`,
  `learned_device_limits`) and `LearnedLimitRepository`.
- jf-media `compatible_audio::BetterTrack` carries the characteristic.
- jf-api `safe_retry` (`LearnedLimits`, `learn_from_retry` from
  PlaybackInfo with direct play or stream off, `learn_from_stop` from
  stop reports), `Caller::learned`, `apply_layers` skipping learned
  limits, `learned_limit_routes` (`GET`/`DELETE
  /rs/Playback/LearnedLimits`), switch `SafeRetry`; decision records list
  `Bolder`.
- Tests: jf-db `learned_limits`, `crates/jf-api/tests/safe_retry.rs`;
  mutation-checked.

## P10.6d: video copy for audio-only transcodes
- Finding: the faithful transcode lists only the transcoding profile's
  video codecs, and Jellyfin's transcoder copies only a listed codec, so
  a video the device plays directly is re-encoded when only the audio
  fails and the transcoding profile names another codec.
- jf-media `video_copy` (`candidate`, `apply`: the source codec first
  when no video reason applies and the output container carries it);
  jf-api `playback_info::keep_video_copy` (switch `VideoCopy`, learned
  limits honoured, recorded as bolder `VideoCopy:<container>:<codec>`).
- Tests: jf-media unit tests, `crates/jf-api/tests/video_copy.rs`;
  mutation-checked.

## P10.6e1: peak bitrate in the probe
- PLAN splits P10.6e into e1 (probe) and e2 (storage, decision layer).
- jf-probe `BitrateBuckets` (bytes per second, 5-second sliding peak),
  MP4 per-track buckets from `stts`/`stsz` (`read_sizes`), Matroska
  `cluster_sizes` (cluster headers and timestamps only),
  `ProbeResult::peak_bitrate`.
- Checked against ffprobe packet sizes on generated constant and bursty
  files (docs/pitfalls.md, "Peak bitrate").

## P10.6e2: peak bitrate stored and used
- jf-db migration 0022 (`item_files.peak_bitrate`; clears
  `file_modified` so every file probes again), saved and loaded with the
  other file facts; jf-core `FileData::peak_bitrate`; jf-library keeps it
  for unchanged files.
- jf-media `MediaSource::peak_bitrate`, `MediaOptions::use_peak_bitrate`,
  `stream_builder::checked_bitrate`/`over_limit`/`peak_tightens` (the
  higher of average and peak, so only ever stricter).
- jf-api: switch `PeakBitrate`, layer `PeakBitrate` recorded when it
  changes a decision.
- Tests: jf-media unit tests, jf-library probing, jf-db round trip,
  `crates/jf-api/tests/peak_bitrate.rs`.

## P10.6f: per-device overrides
- jf-db migration 0023 (`device_overrides`) and
  `DeviceOverrideRepository`.
- jf-media `stereo_downmix::cap_channels` (any channel limit).
- jf-api `device_override` (`DeviceOverride`: extra direct play, bitrate,
  channel limit, layers turned off; validation; `characteristic`),
  `playback_info::apply_override` and `OverrideEffect` (relaxations
  safe-retry aware, recorded as bolder when they end in direct play),
  `device_override_routes` (`GET`/`POST`/`DELETE
  /rs/Playback/DeviceOverrides`), switch `DeviceOverrides`.
- Tests: unit tests, `crates/jf-api/tests/device_overrides.rs`;
  mutation-checked. P10.6 and Phase 10 are done.

## P11.1a: keyframe times in jf-probe
- jf-core `KeyframeData` (Jellyfin's, in ticks; sorted, distinct, inside
  the file). jf-probe `ProbeResult::keyframes` for the first video track:
  Matroska `cue_points` (every `CueTrackPositions`, Jellyfin's scaling)
  with `block_keyframes` as the fallback (shared `BlockHeader`, now with
  the keyframe flag); MP4 `stss` (`Track::sync_samples`) through
  `mp4_keyframes` (presentation times moved by the first edit).
- Fixtures: `keyframes_bframes.mp4`, `keyframes_cues.mkv` and
  `keyframes_no_cues.mkv` (Cues voided by the generator), and
  `<name>.keyframes.txt` oracles from ffprobe's keyframe packets for every
  video clip; `tests/keyframe_fixtures.rs` matches all 53.
- PLAN: P11.1 split into a-c; DTS core copy and Dolby Vision 7 to 8.1
  moved to P11.7 and P11.8.

## P11.1b: keyframes stored per item
- jf-db migration 0024 (`item_keyframes`: duration and a `bigint[]` of
  ticks; clears `file_modified` so every file probes again),
  `ItemKeyframes`, `ItemRepository::save_keyframes` and `keyframes_of`
  (loaded alone, not with the DTO media).
- jf-library: `ScannedItem::keyframes` set with the probed media and
  saved in the same batches; files with more than 100 000 keyframes store
  none (equal HLS segments cut all-intra video exactly).
- Tests: jf-db round trip, jf-library probing and a scan storing them.

## P11.1c: segment planning and the main playlist
- jf-media `SegmentPlan` (`from_keyframes`, `equal_lengths`, lengths in
  ticks; Jellyfin's `ComputeSegments`/`ComputeEqualLengthSegments` test
  cases), `segment_plan::segment_length_ms` (fractional frame rate
  stretch), `MainPlaylistRequest::to_playlist` and `segment_extension`.
- Keyframe cuts whenever the video is copied and keyframes are stored,
  not only for `.mkv` (docs/wire-format.md, "HLS main playlist").
  P11.1 is done.

## P11.2a: Matroska packet reader
- jf-probe `MatroskaDemuxer` (open, `streams`, `seek`, `next_packet`),
  `Packet` and `DemuxStream` (exported with `Rational`); `lacing::Laces`
  (Xiph, EBML, fixed), `ContentEncoding` (header stripping, zlib through
  `flate2`, now a workspace dependency; anything else refused),
  `cue_points::cue_positions`.
- Fix: `SegmentLayout` follows the SeekHead to `Cues`, so P11.1a's
  keyframes now come from the Cues of ffmpeg- and mkvmerge-made files
  instead of the block walk.
- Fixtures: `edge_blocks.mkv` (`scripts/make-edge-blocks.py`) and
  `<name>.packets.txt` ffprobe oracles for eight Matroska clips;
  `tests/demuxer_fixtures.rs` (packets and seeking). PLAN: P11.2 split
  into a-e; jf-probe now also demuxes (AGENTS.md).

## P11.2b: MP4 packet reader
- jf-probe `Mp4Demuxer` (open, `streams`, `seek`, `next_packet`) over
  `Mp4Sample::list` (sample tables, first-edit shift and end, chunk-read
  uncompressed audio); `mp4_probe::Movie`; sample entries keep their raw
  box (`SampleEntry::raw`, the MP4 streams' codec private data); every
  media track keeps its sample locations and `stss`.
- Packet oracles for eight MP4/MOV clips; the demuxer test compares
  stream by stream and allows AC-3/E-AC-3 last-frame durations
  (docs/pitfalls.md, "MP4 demuxer").

## P11.2c1: video sample entries and decode times
- jf-media (now depending on jf-probe): `BoxWriter`, `ColourCodes`
  (ffprobe names to H.273 codes), `Vp9Config` (`vpcC` as ffmpeg derives
  it), `VideoSampleEntry::from_matroska` (avc1, hvc1/dvh1, av01, vp09;
  `fiel`, `colr`, Dolby Vision record, `pasp`, compressor name;
  `DolbyVisionSignal`), `RemuxError`, `decode_times` (reorder depth and
  ffmpeg's guess).
- Fixtures: `<name>.entries.txt` from ffmpeg remuxes
  (`scripts/dump-mp4-entries.py`, run by the fixture generator); tests
  `sample_entries.rs` and `decode_times.rs`. One known difference: ffmpeg
  drops the profile 8 Dolby Vision record behind hvc1; ours keeps it.
- PLAN: P11.2c split into c1 (video) and c2 (audio).

## P11.2c2: audio sample entries
- jf-media `AudioSampleEntry::from_matroska` (mp4a/esds for AAC, MP2 and
  MP3; ac-3/dac3 and ec-3/dec3 through `Ac3Config` from the first
  packet; Opus/dOps; fLaC/dfLa; alac), matching ffmpeg's mov muxer byte
  for byte apart from `btrt` and the measured `esds` bit rates.
- Fixtures: `eac3_stereo.mka`, `mp3_stereo.mka`, `alac_stereo.mka` and
  entry oracles for eight audio clips. P11.2c is done.

## P11.2d: fMP4 writer
- jf-media `InitSegment` (`Fmp4Track`, `TrackKind`; `ftyp`, `moov` with
  `tkhd`/`elst`/`mdhd`/`hdlr`/`minf`/empty `stbl`, `mvex`) and
  `MediaSegment` (`TrackFragment`, `Fmp4Sample`; `moof` and `mdat`),
  after ffmpeg's HLS fMP4 muxer.
- `tests/fmp4_round_trip.rs`: nine Matroska clips (H.264, HEVC, AV1, VP9;
  AAC, AC-3, E-AC-3, FLAC, Opus, ALAC, MP3) and an MP4 clip written as an
  init and two media segments and read back by jellyfin-ffmpeg: same pts,
  sizes and CRC-32 per packet, every frame decodes.

## P11.2e: segment cutting
- jf-media `RemuxSource` (open with the streams to package, `init_segment`,
  `media_segment(plan, n)`), `SourceDemuxer` (Matroska or MP4 by sniffing),
  `TrackTiming` (shift, reorder depth and frame step from the file's
  start), `RemuxError` read/container/segment variants. Video cut at
  keyframes, audio by pts, one packet past the end read for durations.
- `tests/remux_segments.rs` replaces `fmp4_round_trip.rs`: each segment
  made by a fresh source, concatenated, read back by jellyfin-ffmpeg as
  the source (pts, sizes, CRC-32, decoding), each keyframe segment
  starting at its `runtimeTicks`; equal-length plans and audio-only
  sources lose nothing. P11.2 is done.

## P11.3: MPEG-TS segments
- jf-media `TsWriter` (PAT/PMT with CRC-32/MPEG-2, PES with PTS/DTS,
  PCR, stuffing, continuity counters and discontinuity flags),
  `TsPackager` (stream types and payload forms per codec), `AnnexB`
  (avcC/hvcC to start codes, AUD and parameter sets), `Adts`;
  `RemuxSource::ts_segment`. The remux source was split into
  `remux_track`, `segment_window` (`SegmentWindow`, `TimedSample`) and
  `remux_source`.
- Tests: independently made TS segments of seven clips read back by
  jellyfin-ffmpeg at the source's times plus 1.4 s and decoded; keyframe
  segments start at their `runtimeTicks`; VP9, AV1 and FLAC are refused.

## P11.4a: encoding request and job state
- jf-media `EncodingRequest` (every streaming request field with
  Jellyfin's defaults, stream options, the `GetRequested*` getters),
  `stream_copy` (`CanStreamCopyVideo`/`CanStreamCopyAudio`, profile
  scores, range types, metadata removal refused), `EncodingJob`
  (`AttachMediaSourceInfo` stream choice and codec reordering,
  `TryStreamCopy` with the user's transcoding permissions, output bit
  rates, channels, size and frame rate, actual output codecs,
  `ScaleBitrate`).
- PLAN: P11.4 split into a-d.

## P11.4b: HLS codec strings and the master playlist
- jf-media `hls_codec_string` (`HlsCodecStringHelpers`: AAC/HE-AAC, MP3,
  AC-3, E-AC-3, FLAC, ALAC, Opus, H.264, HEVC, VP9, AV1), with H.264 High
  10/4:2:2/4:4:4 profile codes corrected (ADR 0012); `MasterPlaylist`
  (`GetMasterPlaylistInternal` for remuxes: bandwidths, VIDEO-RANGE,
  CODECS, SUPPLEMENTAL-CODECS for Dolby Vision and HDR10+, RESOLUTION,
  FRAME-RATE, subtitle renditions, the HEVC level 5.0 entry);
  `RemuxSource::serves` (copies the native remuxer can package, by
  segment container).
- jf-api `encoding_query` (the HLS controller's parameters with MVC
  validation, stream options from lower-case keys), `legacy_params`
  (`ParseParams`' 34 positions), `variant_url` (the variant query rebuilt
  with the output audio codec, `UrlEncoder.Default`'s safe set),
  `dynamic_hls_routes` (`GET`/`HEAD /Videos/{itemId}/master.m3u8`;
  requests that need a transcode answer 500 until Phase 12);
  `static_stream::SourceChoice`; `QueryParams::keys`.
- Left out until they can be served: SDR fallback and adaptive bit rate
  variants (transcoder) and trickplay lines (docs/wire-format.md).

## P11.4c: main.m3u8 and the HLS segments
- jf-media `HlsVariant` (`StreamState.SegmentLength`, the main playlist
  request and the segment plan from one set of inputs),
  `RemuxSource::open_job` (probes the job's source and packages its
  chosen streams).
- jf-api `GET /Videos/{itemId}/main.m3u8` and
  `GET /Videos/{itemId}/hls1/{playlistId}/{segmentId}.{container}`
  (`hls_segment`: fMP4 init and media segments and MPEG-TS segments cut on
  request on a blocking thread), `HlsJobs` (open playbacks in `AppState`:
  idle limit, replacement per device and play session, a cap),
  `file_response::memory_file`, `ApiRoute::mount_path` and
  `dotted_parameter` for two-parameter route segments,
  `encoding_query::read_video` with each action's required parameters.
- Tests: `tests/hls_segments.rs` fetches every segment of
  `h264_aac_subs.mkv` through the router; the fMP4 concatenation reads
  back in jellyfin-ffmpeg with the source's packets, the MPEG-TS one with
  their counts. jf-probe is a dev-dependency of jf-api.

## P11.4d: audio HLS, live.m3u8, HlsSegmentController
- jf-api `HlsCall` (one extractor for every HLS action, `HlsCall::job`
  for `GetStreamingState`), `encoding_query::read` with `HlsAction` and
  `RequestKind` (each action's own bindings: audio's
  `maxStreamingBitrate`, live's `container` and manifest subtitles,
  segment ticks), the audio master, variant and segment routes,
  `live.m3u8` (500 after the checks: ffmpeg only), `hls_segment_routes`
  (legacy playlist 400, legacy segments 404, `DELETE
  /Videos/ActiveEncodings` through `HlsJobs::stop` with Jellyfin's
  session-or-device match).
- jf-media `EncodingJob` copies fitting audio for audio requests too
  (ADR 0019 notes); ADR 0020 notes the legacy segment routes take a
  token.
- Tests: audio HLS of `aac_stereo.mka` in fMP4 and MPEG-TS read back by
  jellyfin-ffmpeg; the legacy, live and ActiveEncodings answers. P11.4 is
  done.

## P11.5a1: subtitle model, writers and the SubRip loader
- PLAN: P11.5 split into a1, a2, b, c, d, e.
- jf-media `subtitles`: `SubtitleTrack`/`SubtitleEvent` with
  `FilterEvents`, `text_lines` (`StreamReader` decoding and `ReadLine`
  splitting), libse's `TimeCode` and `SubRip` loader (4.0.12, fetched
  from the SubtitleEdit repository for reading), `subtitle_parser`
  (extension dispatch; `srt` only so far), `SubtitleWriter` (Jellyfin's
  SRT, WebVTT, ASS, SSA, TTML and JSON writers).
- `testdata/subtitles`: Jellyfin's subtitle test files; its
  `SrtParserTests` pass.

## P11.5a2: ASS, SSA and WebVTT loaders
- jf-media `subtitles`: `LibseSubtitle` shared across loaders as
  `SubtitleEditParser` does, `substation_alpha` (libse's ASS and SSA
  loaders), `ass_formatting` (`GetFormattedText`), `web_vtt` (with
  `X-TIMESTAMP-MAP`, cue position tags, `FixExtraSpaces`),
  `web_vtt_numbered` (`WebVTTFileWithLineNumber`, `ColorWebVttToHtml`),
  `html_decode` with the HTML 4 entity table (`html_entities_table`,
  generated from Python's list plus `apos`); jf-media uses `regex`.
- Jellyfin's `AssParserTests` and `SsaParserTests` pass; VTT cases added.
- Character set detection of sidecar files moved to P11.5c (PLAN notes
  the two ways to do it).

## P11.5b1: subtitle copies
- PLAN: P11.5b split into b1, b2, b3.
- jf-media `subtitles`: `ExtractedFormat` and `cache_path`
  (`GetExtractableSubtitleFormat`, `PathManager.GetSubtitlePath`),
  `SrtMuxer` and `AssMuxer` (ffmpeg's `srt` and `ass` muxers),
  `subtitle_extraction` (copies of SubRip and ASS/SSA tracks over
  `SourceDemuxer`, the start time shift of ffmpeg without `-copyts`,
  `av_rescale_q` rounding, `SetAssFont`).
- Fixture `ass_vtt_subs.mkv` (ASS out of time order, WebVTT) and
  `scripts/gen-subtitle-oracles.sh` with the oracle files; every copied
  track matches jellyfin-ffmpeg byte for byte. jf-media depends on uuid.

## P11.5b2: subtitle conversions to SRT
- jf-media `subtitles`: ffmpeg 7.1's `text`, `webvtt` and `mov_text`
  decoders to ASS events (`text_decoders`, `MovTextDecoder`: tx3g header,
  `styl`/`hlit`/`hclr`/`twrp` boxes, font table), its `srt` encoder
  (`SrtEncoder`, `HeaderStyle`/`AssStyle` as `ass_split` reads them back:
  the tag stack, override codes, `\r`, legacy alignment) and the ffmpeg
  CLI's packet times (`SrtConversion`); Matroska WebVTT blocks are split
  as `matroska_parse_webvtt` does. `SrtMuxer` clamps starts that go back.
- `subtitle_extraction` converts these tracks (`Output::Converted`).
- Fixtures `styled_subs.mp4` (mov_text from styled ASS with a
  non-default style) and `styled_vtt.mkv` (WebVTT tags, entities,
  braces); every converted track matches jellyfin-ffmpeg byte for byte.

## P11.5b3: subtitle extraction during the scan's probe
- jf-probe: `MatroskaDemuxer::select_streams` and
  `Mp4Demuxer::select_streams` read only the chosen streams (Matroska
  peeks each block's track number and skips the rest).
- jf-media: `SubtitleCache` (Jellyfin's subtitle cache folder, track
  paths, `store_extracted`, `is_current` over a `source.txt` record of
  the file's size and modification time; atomic writes);
  `subtitle_extraction::requests` and `probe_start_time`; extraction
  reads only the requested streams. `cache_path` moved into
  `SubtitleCache::track_path`. jf-media uses tempfile in tests.
- jf-library: `ProbeHook`/`ProbedMedia`, run on the probing thread for
  each new or changed file (`ScanConfig`, `ScanSettings`, `ProbeOptions`
  gain the hook); jf-api installs the subtitle extraction hook writing
  below `ServerPaths::internal_data_dir()`.
- ADR 0021 notes: a second, filtered pass rather than the bitrate walk;
  no reprobe of already probed files (P11.5d covers them).

## P11.5c1: subtitle stream routes for embedded tracks
- PLAN: P11.5c split into c1 (routes, embedded tracks), c2 (sidecar
  subtitles on scans), c3 (serving sidecars).
- jf-media: `SubtitleConversion` (`GetSubtitles` after the readable file:
  same format as is, else parse, `FilterEvents`, write; the VTT time
  map); `SubtitleCache::ensure_current` (probe and extract unless the
  record matches); temporary cache files named per write.
- jf-api: `subtitle_routes` (`Stream.{format}` with and without a start
  position, anonymous with optional user visibility; `subtitles.m3u8`),
  `SubtitleExtractions` in `AppState` (one extraction per source at a
  time, also used by the scan's probe hook), `file_response::content`,
  `item_list::visible_to_request` (moved from `image_routes`). jf-probe
  is now a normal dependency of jf-api.
- `RoutePaths` matches segments with a literal start and a parameter
  regardless of case (`Stream.{routeFormat}`, and the existing
  `stream.{container}` routes).
- ADR 0020 notes: subtitle stream routes stay anonymous.

## P11.5c2a: external file names
- PLAN: P11.5c2 split into c2a (names) and c2b (probing, numbering,
  rescans); Jellyfin numbers external streams before the file's own.
- jf-naming `external_path_parser`: `parse_file` (`ExternalPathParser`:
  language, title, default/forced/hearing-impaired flags) and
  `external_files` (`GetExternalFiles` matching against the video's
  name), `ExternalKind`, `ExternalFile`, `ExternalFlags`; Jellyfin's
  parser and name-matching tests pass with the real culture list.

## P11.5c2b1: sidecar probing and file positions
- PLAN: P11.5c2b split into b1 (probing, positions) and b2 (the scan).
- jf-probe `probe_sidecar`: text subtitle files recognised by content as
  ffmpeg's demuxers do (SubRip, WebVTT, ASS/SSA, SAMI, MicroDVD with its
  frame-rate time base, UTF-16 with a mark), PGS and VobSub by their
  start, other files through `probe_reader` (`.mks`, audio). Samples and
  jellyfin-ffprobe oracles in `testdata/subtitles/sidecars`
  (`scripts/gen-sidecar-fixtures.sh`); the streams `media_info` makes
  from both are equal.
- jf-media `file_position` (`EncodingHelper.FindIndex`), used by
  `RemuxSource::open_job` (external streams are refused,
  `RemuxError::ExternalStream`) and the subtitle routes' cache lookup;
  HLS and subtitle tests with a sidecar numbered first.

## P11.5c2b2: sidecars on scans
- jf-library `build::sidecar_streams`: `Sidecars` (matched over the
  video's folder and internal metadata folder, listed once per scan,
  sorted ignoring case), their streams (`probe_sidecar`, `MergeMetadata`,
  flags for single-stream files), `numbered` (external streams from 0,
  the file's own after). `probe_media` plans probes in `plan_probes`: a
  changed file or sidecar set probes again.
- jf-core `FileData::sidecar_files`; migration 0025
  `item_files.sidecar_files` (videos with sidecars probe once more);
  jf-db writes it as a JSON array per row (`FileColumns`).

## P11.5c3: serving sidecar subtitles
- ADR 0022: character sets of sidecar subtitles by `chardetng` with
  `encoding_rs` (jf-media `subtitles::text_encoding::to_utf8`), not a
  UTF.Unknown port; jf-media depends on both.
- jf-api `subtitle_routes`: sidecars read as `GetReadableFile` does (PGS
  raw as `pgssub`; parser formats re-encoded to UTF-8; `.mks` through a
  cache folder of its own; ffmpeg-only formats 500 until Phase 12).

## P11.5d: extraction when PlaybackInfo answers, PGS
- jf-media `SupMuxer` (ffmpeg's `sup` muxer behind the CLI); extraction
  copies PGS (`supports_image`, `requests(probe, images)`); the cache
  record notes image tracks (`is_current`/`ensure_current`/
  `store_extracted` take `images`).
- jf-probe: PGS width and height from the first presentation segment
  (Matroska).
- jf-api `SubtitleExtractions::prepare` (started by `playback_info`) and
  `CacheTarget` (the source's cache or an `.mks` one); `Stream.pgssub` of
  embedded PGS answers; the test fixture exposes `data_path`.
- Fixture `pgs_subs.mkv` from a hand-built PGS stream
  (`scripts/make-pgs-sup.py`) with its `.sup` oracle; matches
  jellyfin-ffmpeg byte for byte.

## P11.5e1: fallback fonts and remote subtitles
- PLAN: P11.5e split into e1 and e2 (upload and delete, media folders
  read-only).
- jf-api `subtitle_admin_routes`: `/FallbackFont/Fonts[/{name}]` over
  `ConfigStore::encoding()` (read-only `encoding.toml`), and the remote
  subtitle search, download and fetch routes as Jellyfin answers them
  without providers.
- `api_router::router_from` mounts rows that differ only in parameter
  names under the first row's names.

## P11.5e2: subtitle upload and delete
- ADR 0023: subtitle edits never touch media folders (uploads in the
  metadata folder, media-folder sidecars hidden instead of deleted).
- jf-api `subtitle_edit_routes`; jf-library `scan::refresh_item_media` and
  `ScanCoordinator::refresh_item_media` (the scan's probe for one item;
  `ScanConfig::settings`, `library_scan::probe_options`); scans carry and
  skip hidden sidecars.
- jf-core `FileData::hidden_sidecars`, migration 0026
  `item_files.hidden_sidecars`.

## PLAN: P11.6 moved to P12.3b
- The audio-only transcode path needs the ffmpeg runner (P12.2) and the
  software argument builder (P12.3); Phase 11 ends with P11.5.

## P12.1a: the media backend chain
- PLAN: P12.1 split into a (chain, policy, routes) and b (ffmpeg
  discovery, warning, PlaybackInfo).
- jf-media `media_backend` (`MediaBackend`, `BackendVerdict`,
  `BackendKind`, `NativeRemux`, `FfmpegBackend`) and `backend_chain`
  (`BackendChain`, `FallbackPolicy`, `Selection` with the declines);
  `RemuxSource::check` gives the reason a job is not a remux (an external
  audio file is one).
- jf-api `TranscodingOptions` (`transcoding.toml`), `AppState::backends`,
  `stream_routes::choose_backend` in the master, variant and segment
  routes (an ffmpeg choice answers 500 until P12.2).

## P12.1b: ffmpeg at startup, PlaybackInfo refusals
- jf-media `ffmpeg_binary` (`FfmpegBinary::find`: `--ffmpeg`/
  `JELLYFIN_FFMPEG`, `EncoderAppPath`, `$PATH`; version 4.4 or later, or
  Jellyfin's library minimums; ffprobe beside it).
- jf-server `--ffmpeg`; jf-api `AppState::find_ffmpeg` at startup,
  `ServerWarnings` (logged and kept for the dashboard), `AppState::ffmpeg`
  now an `FfmpegBinary`.
- jf-api `transcode_backend::refuse_unservable`: PlaybackInfo clears
  `SupportsTranscoding` and the URL of sources no backend serves.
- Test fixtures start with a pretend ffmpeg; `docs/deployment.md`
  describes the lookup.

## P12.2a: ffmpeg jobs (TranscodeManager core)
- PLAN.md splits P12.2 into a (manager core) and b (throttler, segment
  cleaner).
- jf-media `ffmpeg_progress` (`FfmpegProgress::parse`, Jellyfin's
  `JobLogger` reading, `TimeSpan` parsing), `ffmpeg_command` (spawn with
  piped stdin/stderr, the log file with the command line and every stderr
  line, the exit waiter), `transcoding_job` (`TranscodingJob`,
  `JobIdentity`, `stop`: `q`, 5 s, kill), `transcode_manager`
  (`TranscodeManager`: start and wait for the output, lookups by play
  session and by path ignoring case, active requests, ping and kill
  timers as generation-counted tokio tasks, kills with HLS/progressive
  file deletion and retries; `empty_transcode_folder`, `ffmpeg_log_file`;
  `TranscodeTimings` shorten the waits in tests).
- jf-media now depends on tokio, tracing, thiserror and chrono.
- jf-api `AppState::transcodes`, `transcode_folder`,
  `empty_transcode_folder` (called by jf-server at startup); playback
  start/progress (and the legacy forms) ping jobs, stops kill them,
  `/Sessions/Playing/Ping` pings, `DELETE /Videos/ActiveEncodings` kills
  them with their files.
- A failed start kills the job and deletes its files (Jellyfin leaves the
  exited job registered).
- Tests run real jellyfin-ffmpeg (`-re` lavfi test pattern into HLS and
  MPEG-TS) in temp folders; skipped without it.

## P12.2b: throttler and segment cleaner
- jf-media `job_pacing` (`JobPacing::for_stream` with Jellyfin's
  conditions, `PacingSettings`, `PacingSource`), `transcoding_throttler`
  (`TranscodingThrottler`, `ThrottleInputs::allows_throttle`: HLS by
  position, progressive by bytes), `segment_cleaner` (`SegmentCleaner`:
  segments wholly older than the keep time, index parsing as Jellyfin's).
- `TranscodingJob` records the download position and bytes downloaded,
  pauses and resumes for the throttler, and resumes before `q` on stop.
- `FfmpegBinary::pause_key_supported` from ffmpeg's runtime key help
  (`?q` on stdin, about 1 s at startup) and `pause_keys`.
- `TranscodeManager::new` takes the settings source; `JobStart::pacing`;
  `start` takes the `FfmpegBinary`. jf-api reads the settings from
  `encoding.toml`.
- Tests throttle and clean a full-speed jellyfin-ffmpeg HLS encode.

## P12.3a1: audio arguments
- PLAN.md splits P12.3 into a1 (audio arguments), a2 (video arguments),
  a3 (inputs and command lines), a4 (HLS through ffmpeg), a5 (progressive
  through ffmpeg); P12.3b stays.
- jf-media `down_mix_algorithm` (`DownMixAlgorithm`, Jellyfin's 15
  filters, `channel_layout`), `audio_arguments` (`AudioArguments`:
  `hls`, `progressive_video`, `progressive_audio`, `filters`;
  `audio_encoder`, `encoder_channel_limit`, `vbr_parameters`,
  `AudioEncodingSettings` with Dave750 and boost 2 by default).
- `EncodingJob` gains `transcoding` (HLS or progressive), the encoder and
  HLS channel rules of `GetNumAudioChannelsParam`,
  `output_audio_sample_rate` and `breaks_on_non_key_frames`.
- Tests: Jellyfin's argument strings for HLS, audio-only HLS and
  progressive output, channel rules, VBR steps, and every downmix filter
  run through jellyfin-ffmpeg with its mixed levels checked.

## P12.3a2: video arguments
- jf-media `video_arguments` (`VideoArguments`: `quality`,
  `hls_key_frames`, `filters`, `hls`, `progressive`; `video_encoder`,
  `EncoderPreset`, `DeinterlaceMethod`, `VideoEncodingSettings` with
  Jellyfin's defaults) for libx264, libx265 and SVT-AV1 software encodes
  and ffmpeg copies.
- jf-media `resolution_limit` (`ResolutionLimit::normalize`, Jellyfin's
  `ResolutionNormalizer`); `EncodingJob` lowers video encodes' size
  ceilings to their bit rate, or keeps the source's size when the
  requested bit rate is at least the source's.
- Tests: Jellyfin's strings for HLS, event and progressive encodes,
  copies, profiles, levels and scale filters; real encodes of a lavfi
  pattern (High 4.1, 1280x720, keyframes exactly every 6 s) and of the
  interlaced (bwdif double rate: 48 progressive fps) and rotated fixtures.

## P12.3a3: whole command lines
- jf-media `command_line` (`CommandLine`: `input_modifier`, `fast_seek`,
  `inputs`, `map`, `threads`, `hls`, `progressive_video`,
  `progressive_audio`; `TranscodeSettings`, `HlsOutput`).
- Tests: Jellyfin's strings (HLS fMP4 line, seeking with the remux
  half-second, the end clamp and >24 h times, external audio maps, thread
  limits, progressive MP4 and audio lines) and end-to-end runs on a
  generated HEVC + 5.1 AC-3 source: fMP4 HLS (header, four 6 s H.264 +
  stereo AAC segments), MPEG-TS HLS seeked to 12 s as segment 2 (starting
  on a keyframe at 22 s, Jellyfin's 10 s mux delay), progressive
  MP4/MKV/TS, MP3 and M4A.

## P12.3a4a: HLS through ffmpeg
- PLAN.md splits P12.3a4 into a (HLS segments through ffmpeg, settings)
  and b (`live.m3u8`, legacy segment routes).
- jf-api `hls_transcode` (`GetDynamicSegment`: output paths, the restart
  rules, `restart_at`, `start` with the log prefix and `JobPacing`,
  waiting for complete segments, `SegmentServed` ending requests and
  moving the download position when the body is dropped).
- jf-api `encoding_settings` (`EncodingSettings`: `encoding.toml` keys as
  options, `transcode()` and `pacing()` with Jellyfin's defaults and
  Dave750); `ConfigStore::encoding_as`; the pacing source uses it.
- jf-api `file_response::physical_file_keeping` (`ServedFile`, a guard
  held by the body).
- jf-media `TranscodeManager::lock` (`LockAsync`), public
  `TranscodingJob::resume_from_throttle`.
- Master and variant playlists serve ffmpeg choices; tests updated
  (transcode playlists 200, 500 without ffmpeg).
- Test fixtures: the pretend ffmpeg path no longer runs (a system ffmpeg
  6.1 is on `$PATH` here); `fixture_with_real_ffmpeg` with short
  timings. `tests/hls_transcodes.rs` plays a generated 60 s HEVC + 5.1
  source as H.264/AAC fMP4: segments in order, a seek to segment 25
  (restart), `DELETE /Videos/ActiveEncodings`, and a timed-out session.

## P12.3a4b: live.m3u8 and the legacy segment routes
- jf-api `hls_transcode::live_playlist` (`GetLiveHlsStream`: an event
  playlist started under the playback's lock, `MinSegments` waited for,
  fMP4 header names rewritten), `StartAt`, `SegmentServed` without a
  download position for the legacy routes.
- jf-api `hls_segment_routes`: the legacy audio and video segment routes
  serve transcode-folder files (path checks, Jellyfin's 400/404 texts,
  request counting on the playback's playlist).
- Tests: live TS and fMP4 playlists and their segments through the
  legacy route, path escapes; the seek test now uses a 10-minute MPEG-2
  source and segment 290 (the 60 s HEVC jump could be waited for at
  ffmpeg's speed).

## P12.3a5a: progressive streams through ffmpeg
- PLAN.md splits P12.3a5 into a (the stream routes) and b (universal
  audio).
- jf-api `progressive_transcode` (`GetTranscodedFile`: output path and
  container rules, job start with Jellyfin's superfast preset, the 1 s
  settle for video, `ProgressiveReader` as `ProgressiveFileStream`,
  `Accept-Ranges: none`, HEAD without a job); `stream_routes::progressive`
  builds the job from the query (`HlsAction::Progressive`).
- jf-media `NativeRemux` declines progressive jobs with its reason.
- Test helpers `common::make_source` and `common::store_as_heat` (shared
  by the HLS and progressive end-to-end tests).
- Tests: whole MP4, MKV and TS video and MP3/M4A audio transcodes probed;
  a client hanging up after 64 KiB (job killed by its timer, output
  deleted); `/Sessions/Playing/Stopped` stopping an open stream.

## P12.3a5b: universal audio transcodes
- jf-api `universal_transcode` (`UniversalAsk`, `UniversalHttp`,
  `transcode`: Jellyfin's `HlsAudioRequestDto` and `StreamingRequestDto`
  fields, the segment container rule, copy when only the container did
  not fit, reasons from the transcoding URL kept comma-only).
- jf-api `dynamic_hls_routes::master_response` (`MasterCall`), shared by
  the master routes and universal audio; `universal_audio_routes` reads
  `audioBitRate` and `enableAudioVbrEncoding`.
- Tests: progressive MP3 and AAC universal streams of a 5.1 FLAC song
  probed as stereo; an HLS universal request played master → variant →
  segment.

## P12.3a6 (benchmark only): segment-parallel encoding measured
- `scripts/bench-segment-parallel.py` and docs/performance.md: on the
  2-core dev container two ffmpeg workers on consecutive segment ranges
  doubled the time to the first segment and saved nothing by segment 20.
- ADR 0024 notes the result; PLAN.md moves P12.3a6 after P12.4, to be
  built and benchmarked on a host with many cores.

## P12.3a7a: adaptive starting presets (ADR 0025)
- PLAN.md splits P12.3a7 into a (speed reading, learning, starting
  preset) and b (preset changes during playback).
- jf-media `FfmpegProgress::speed` (ffmpeg's `speed=`, padded or not; not
  a progress report on its own).
- jf-media `EncoderSpeeds` (`encoder_speeds.rs`): per-host speeds keyed by
  `SpeedKey` (output height class, source codec, encoder, preset, other
  encodes 0-3), an average weighted 0.3 towards each new run, kept in
  `<data>/data/encoder-speeds.txt` under a host line (CPU model, cores,
  ffmpeg version; another host starts empty). `SpeedLearning` on
  `JobStart`: the job keeps ffmpeg's speed once 10 s are written and
  until the first throttle pause, and records it when ffmpeg exits.
- jf-media `AdaptivePresets` (`adaptive_presets.rs`): the ladder from
  Jellyfin's default to medium, the slowest preset keeping the margin,
  one untried step when there is 1.25 × the margin to spare;
  `adaptive_presets::plan` for x264/x265 encodes of file sources (an
  admin's `EncoderPreset` wins, every choice logged with its reason).
- jf-api: `TranscodingOptions` `AdaptiveEncoderPreset` (off) and
  `AdaptivePresetMargin` (2, at least 1.2); `ConfigStore::save_transcoding`;
  `AppState::encoder_speeds` (opened when ffmpeg is found) and
  `plan_preset`, used by HLS and progressive transcodes.
- `scripts/bench-encoder-presets.py` and docs/performance.md: on the
  2-core dev container medium keeps 3.07× at 720p and veryfast 1.94× at
  1080p, so the learned choice is medium for 720p and veryfast for
  1080p; slower than medium gains nothing with Jellyfin's x264 options.
- Tests: speed parsing, the store's weighting, file and host check, the
  chooser on the measured speeds and its exploring steps, a real ffmpeg
  job teaching its speed, and a progressive transcode starting at
  veryfast from learned superfast speeds and learning veryfast.

## P12.3a7b: preset changes during playback (ADR 0025)
- jf-media `PlaybackSteps` (`playback_steps.rs`, `RunningEncode`): one
  step slower after the hold with 1.5 × the margin (or throttled ahead),
  one step faster with more encodes running or a recent speed under the
  margin, on `AdaptivePresets`'s ladder; `TranscodingJob::running_encode`
  (recent speed from the output positions of the last seconds since the
  last throttle pause), `JobStart::playback_steps`, `EncodeStart::forced`.
- jf-media `VideoEncodingSettings::x264_reference_frames` (`ref=`), pinned
  to 1 for steppable encodes so that veryfast to medium write the same
  parameter sets (an fMP4 header stays valid across a change).
- jf-api `hls_transcode`: `preset_step` on segment requests (two complete
  segments ahead for a slower step), `change_preset` (a seek restart at
  the segment being written), `plan_encoder`; `TranscodingOptions`
  `AdaptivePresetDuringPlayback` (off) and `AdaptivePresetHoldSeconds`
  (60). x265 encodes and event playlists do not change.
- Tests: the rule's cases; a real-time encode's recent speed; an HLS
  playback stepping slower at a segment boundary with the same header,
  no decode errors and no frame gap, held, then stepping back faster.

## P12.3b1: video copied, audio transcoded, end to end
- PLAN.md splits P12.3b into b1 (this) and b2 (dynamic HDR metadata and
  Dolby Vision tags on copies).
- The copy branches of our HLS and progressive video arguments checked
  against `GetVideoArguments` and `GetProgressiveVideoArguments`: they
  already match outside the Dolby Vision and metadata removal parts (b2).
- Test helper `common::make_coded_source` (the source's video codec
  chosen by the test).
- Tests (`tests/audio_only_transcodes.rs`, real jellyfin-ffmpeg): H.264
  with AC-3 played as H.264 and AAC through HLS in MPEG-TS (a far segment
  at its playlist time), HEVC copied into fMP4 tagged `hvc1`, and MPEG-TS,
  MP4 and Matroska progressive streams; no video encoder ran.
- The preset-change test of P12.3a7b now allows a short overlap where two
  encodes meet: the restart's seek runs without `-accurate_seek` (as
  Jellyfin's restarts do), so the new encode may begin a frame or two
  early under load. Gaps still fail it.

## P12.3b2: dynamic HDR metadata and Dolby Vision tags on copies
- jf-media `BitstreamOptions` (`bitstream_options.rs`): the five bitstream
  filter options Jellyfin checks, probed by `FfmpegBinary::find`
  (`ffmpeg -h bsf=<filter>`), carried by `EncoderOptions` and the job;
  `AppState::encoder_options` gives them to every streaming job.
- jf-media `HdrMetadataRemoval` (`hdr_metadata_removal.rs`):
  `ShouldRemoveDynamicHdrMetadata`, `CanEncoderRemoveDynamicHdrMetadata`
  and the removal filters; the copy decision (`stream_copy`) allows copies
  whose removal ffmpeg can do, and `RemuxSource::check` declines them.
- `VideoArguments`: Dolby Vision tags for Dolby Vision clients (`dvh1`,
  `hvc1` for 8.4, `dav1`, with `-strict -2`), `hvc1` otherwise; removal
  filters after Annex B in HLS and MPEG-TS, alone in other progressive
  copies (a correction, ADR 0019 notes).
- Tests: removal plans and filters by capability; tags, filters, copy
  decisions and native declines for profiles 8.1, 8.4 and 7 and HDR10+;
  every filter run through jellyfin-ffmpeg; the options found on
  jellyfin-ffmpeg; an HLS fMP4 copy of a Dolby Vision 8.1 source tagged
  `dvh1` for a Dolby Vision client and `hvc1` for an HDR10 one.

## P12.4a: software tone mapping
- PLAN.md splits P12.4 into a (tone mapping) and b (subtitle burn-in).
- jf-media `FfmpegBinary::tonemapx_supported` (`ffmpeg -filters`),
  carried by `EncoderOptions`/`EncodingJob::tonemapx`.
- jf-media `VideoArguments::filters`: `IsSwTonemapAvailable` (HDR of 10
  bits or more, `video_color_bit_depth`), the HDR input `setparams`
  (`GetInputHdrParam`) and `tonemapx` with `ToneMapping` (the
  `Tonemapping*` options) in place of `format=yuv420p`.
- jf-api `EncodingSettings` reads `TonemappingAlgorithm`, `Desat`, `Peak`,
  `Param` and `Range` with Jellyfin's defaults.
- Tests: the filter chains for PQ and HLG, tuned options, no `tonemapx`,
  8-bit sources; the settings mapping; an HDR10 HEVC source played by an
  SDR H.264 client through HLS comes out as 8-bit BT.709.
- Fixed a race in P12.3a7b's preset changes: the old job could finish
  the chosen segment and start the next before it stopped, and that
  stale next segment let a half-written segment be served (a 0.6 s gap
  under load). Every segment from the restart point on is now deleted
  after the kill.

## P12.4b1: picture subtitle burn-in
- PLAN.md splits P12.4b into picture (b1) and text (b2) subtitles.
- jf-media `EncodingJob::encodes_subtitle` (`ShouldEncodeSubtitle`) and
  `burnt_picture_subtitle`.
- jf-media `VideoArguments::filters`: `-filter_complex` with the
  subtitle scaling (`GetGraphicalSubPreProcessFilters`,
  `GetFixedOutputSize` with .NET's half-to-even rounding) and `overlay`;
  `GetNegativeMapArgsByFilters` before the video options in HLS and
  progressive encodes; progressive `-start_at_zero` left out for sidecar
  picture subtitles, as in Jellyfin.
- jf-media `CommandLine`: `-canvas_size`, the sidecar as a second input
  (seeked, with the probe options; `.idx` for VobSub), `-map 1:<n> -sn`
  and external audio as input 2.
- Tests: scaling and output sizes; an HLS transcode of `pgs_subs.mkv`
  burning in its PGS track and, separately, a `.sup` sidecar, with the
  drawn frames found by PSNR and both alike.
- The P12.3b1 MPEG-TS copy test pings before its far segment: under load
  its probes outlasted the fixture's 1.5 s ping timeout, and the kill
  deleted the segment while it was being served.

## P12.4b2: text subtitle burn-in
- jf-probe `matroska_attachments` (attached files with their data
  offsets; `MatroskaAttachment::data_start`).
- jf-media `attachment_extraction::extract_attachments`: Jellyfin's
  `ExtractAllAttachments` without ffmpeg.
- jf-media `text_encoding::character_set` (`GetSubtitleFileCharacterSet`
  for `charenc`), `TextSubtitleFile` and `EncodingJob::text_subtitle_file`,
  `burnt_text_subtitle`, `subtitle_shift_seconds`;
  `VideoArguments`: `GetTextSubtitlesFilter` with
  `escape_subtitle_filter_path`; `AudioArguments`: the `asetpts` shift.
- jf-api `burn_in_files::prepare` before HLS and progressive ffmpeg starts
  (fonts extracted, the cached or sidecar subtitle file and its
  character set found); `progressive_transcode::start_job`.
- Tests: leaf names; character sets; the progressive shifts; a path with
  `'` and `:` read by jellyfin-ffmpeg; HLS burn-in of an embedded ASS
  track with its font attachment extracted, of an embedded SRT, and of a
  Windows-1252 SRT sidecar with `charenc=windows-1252`.

## Adaptive encoder presets on by default
- At the user's request, `AdaptiveEncoderPreset` and
  `AdaptivePresetDuringPlayback` default to true (ADR 0025 notes). The
  settings test checks both defaults, that the first switch turns both
  off, and the hold's one-second floor (a check P12.3a7b meant to add).

## P12.3a6a: segment-parallel worker groups (jf-media)
- PLAN.md splits P12.3a6 into the worker group (a) and the HLS
  integration (b); the user asked for it on by default.
- jf-media `segment_workers`: `ParallelPlan` (workers, chunk size, the
  chunk command and segment path closures), a coordinator behind one
  `TranscodingJob`: one worker until the first segment is complete, then
  up to `workers`; no new chunks while paused or stopping; the contiguous
  frontier as progress; the last file of unfinished chunks deleted; a
  failing worker ends the group with its code. `JobStart::parallel`.
- `TranscodingJob`: several workers' inputs (keys reach all),
  `is_parallel`, `chunk_status`, `parallel_frontier`; `JobState::new`.
- `CommandLine::hls_chunk` (`ChunkOutput`, `ChunkFiles`): exact seek,
  `-to` end, per-worker threads, own playlist and fMP4 header.
- Tests: chunk ranges; the chunk command line (which caught segments
  being renamed with the playlist); a real 2-worker group of 4 chunks
  joining frame for frame; a stopped group leaving only whole segments
  (fails if the unfinished segments are kept).

## P12.3a6b: segment-parallel HLS encoding, on by default
- jf-api `TranscodingOptions`: `SegmentParallelWorkers` (0: one per 8
  cores up to 4, shared with running encodes; 1: off) and
  `SegmentParallelChunkSeconds` (60).
- jf-api `hls_transcode`: `parallel_plan` (HLS VOD video encodes with more
  than one chunk left; threads split across workers; no speed learning
  or preset changes), `ChunkCommandParts`, `WorkerLogs`; completeness,
  the current index and restarts from the chunks.
- Tests: worker counts; a 2-worker HLS playback across five chunks
  decoding with the first header and no frame gap; a far seek restarting
  the group with an exact seek. They found the header request waiting
  for the whole group to finish, now fixed.

## Segment-parallel worker count settings (between P13.1 sub-steps)

- jf-api `TranscodingOptions`: `SegmentParallelCoresPerWorker` (default 8)
  and `SegmentParallelMaxWorkers` (default 4) size the automatic worker
  group (`SegmentParallelWorkers` 0), both clamped to at least 1; a
  personal server can set e.g. 2 and 8 to give one playback most cores.
- jf-media `cpu_cores`: `logical()` and `physical()` (distinct
  `physical id`/`core id` pairs in `/proc/cpuinfo`, falling back to the
  logical count). Groups are sized on physical cores; `-threads` per
  worker still divides the logical ones.
- ADR 0024 notes updated.

## P13.1a Refresh options and scoped refreshes

- jf-core `MetadataRefreshMode` (None < ValidationOnly < Default <
  FullRefresh) and `RefreshOptions` (metadata and image modes, the two
  replace flags).
- jf-library `RefreshScope` (root item and options) and `RefreshTargets`
  (the scan's refreshed items with their options; overlapping scopes take
  the strongest modes and either flag). `ScanSettings.refresh` takes the
  scopes; the scan forces NFO reads for `FullRefresh`, `ReplaceAll*`, and
  under `Default` a first refresh or one past
  `AutomaticRefreshIntervalDays`; `ReplaceAllMetadata` merges through the
  new `metadata::replace_local_metadata` (NFO, then the path's values,
  locked fields kept); images `FullRefresh`/`ReplaceAllImages` reprobe
  the file (embedded pictures come back after folder artwork is
  deleted); `ReplaceAllImages` drops NFO and embedded images before they
  are read again and keeps uploads.
- `ScanCoordinator::request_refresh` / `refresh_and_wait` queue scopes
  that the next scan passes to every library.
- Tests: scoped full refresh, the interval rule, replace-all with locks,
  embedded pictures returning, NFO images replaced with uploads kept, the
  coordinator refreshing a library (all sabotage-checked).

## P13.1b Local metadata providers

- jf-library `LocalMetadataProvider` (name, `order`, the file it reads
  for a scanned item, `read` returning `LocalMetadata` or none) and
  `NfoProvider` (`Nfo`, the NFO readers moved from the local metadata
  step); `build::ordered` sorts providers by the library's
  `LocalMetadataReaderOrder`, then `order`, then registration.
- The local metadata step reads every provider's file for an item when
  any of them changed (or a refresh forces it) and takes the first
  provider with metadata. `ScanSettings.local_providers` /
  `ScanConfig.local_providers` carry them.
- jf-providers `MetadataProviders` registers `NfoProvider` (now depends
  on jf-library, allowed for L3); jf-api hands its local providers to the
  scan config.
- Tests: ordering, the first provider with metadata winning, an empty
  higher source falling through, a changed lower source rereading
  (sabotage-checked).
- Fixed a flaky test fixture: `scripts/add-dovi-record.py` parsed every
  child of Matroska `Tracks` as a TrackEntry, and ffmpeg's leading
  CRC-32 element (random with the track UIDs) failed that about 1 run in
  10; it now skips the CRC-32 (stale after the rewrite anyway).

## P13.2a Item refresh endpoint

- jf-api `ITEM_REFRESH_ROUTES`: `POST /Items/{itemId}/Refresh`
  (elevation; modes bound case-insensitively through the wire enum, bad
  values 400 before the 404 lookup; `regenerateTrickplay` bound and
  unused) queues a `RefreshScope` and answers 204.
- `ScanCoordinator::queued_refreshes`; the API test fixture exposes the
  coordinator.

## P13.2b Metadata editor save

- jf-api `ITEM_UPDATE_ROUTES`: `POST /Items/{itemId}` (`UpdateItem`,
  elevation): `item_update::apply_edit` maps the editable `BaseItemDto`
  fields (names and recomputed sort name, text, lists, provider ids
  without empty values, dates, ratings, settings, locks, episode, audio
  and series fields, people keeping known photos and sort orders); a
  series `Status` that does not parse is a 400 before anything is
  written. The item's parental rating values are recomputed from its
  display parents; series, season and album edits cascade ratings and
  the tag diff to their children; a folder's `LockData` change locks or
  unlocks every descendant; a series display order change queues a
  full replace-all refresh. Database only (ADR 0018).
- jf-library `assign_parental_rating` (one item and its display
  parents) and `display_parent` are public.

## P13.2c Metadata editor options and content types

- jf-api `GET /Items/{itemId}/MetadataEditor`: parental ratings of the
  server country, the item kind's external ids, countries, cultures
  (once per display name, sorted), and for items in a library without a
  type (or with an override) the content type options in the server's UI
  culture (shows only unless a type is inherited) and the override.
- `POST /Items/{itemId}/ContentType` replaces the override for the
  item's containing folder in `ServerConfiguration.ContentTypes` (blank
  removes it). Scans do not apply overrides yet: P13.5 added to PLAN.
- jf-providers `ExternalId` and `MetadataProviders::external_ids`
  (Jellyfin's 19 built-in `IExternalId`s); `AppState.metadata_providers`
  holds the registry and feeds the scan config.

## P13.3 Item lookup and remote images

- jf-api `ITEM_LOOKUP_ROUTES`: `GET /Items/{itemId}/ExternalIdInfos`
  (the kind's built-in external ids), the nine `POST
  /Items/RemoteSearch/*` searches (bound, `[]`; Person needs elevation)
  and `POST /Items/RemoteSearch/Apply/{itemId}` (provider ids replaced,
  full replace-all refresh queued, `replaceAllImages` default true).
- `REMOTE_IMAGE_ROUTES`: `GET /Items/{itemId}/RemoteImages` (empty
  result after binding), `.../RemoteImages/Providers` (`[]`) and `POST
  .../RemoteImages/Download` (fetched through `RemoteImageFetcher`,
  stored as an uploaded image).
- `image_upload::attach_image` (moved from the upload route) stores an
  image file under the data folder and saves the item's images.

## P13.4 Unmatched items report

- jf-api `UNMATCHED_REPORT_ROUTES` (`/rs/`, ADR 0005): `GET
  /rs/Library/Unmatched` lists movies and series without provider ids,
  paged, optionally below a library; switch `UnmatchedReport` in
  `extensions.toml` (on by default).
- jf-db `PresenceFilters::has_any_provider_id`.
- The P13.3 commit carried a stale `docs/api-coverage.md` (its check run
  was read before it finished); regenerated here (ItemLookup 11/11,
  RemoteImage 3/3), and both steps' full checks pass.

## P13.5 Content type overrides in scans

- jf-library `ContentTypeOverride` (`from_pair`: Jellyfin's collection
  type names, case-sensitive; types without a resolver kept as none) and
  `partition`: a walked tree split into the library-typed rest and each
  overridden folder's subtree, recursively, the innermost override
  winning; a media folder inside an override path takes its type.
  `FolderTree::folders`, `subtree` and `without`.
- `BuildContext.content_types`, `ScanSettings.content_types` and
  `ScanConfig.content_types`; jf-api reads them from
  `ServerConfiguration.ContentTypes` for each scan. Without overrides the
  build resolves trees directly, as before.
- Tests: a mixed library's overridden folders resolved as shows and
  movies, nested overrides, an override on the media folder, an
  unsupported and an invalid type (sabotage-checked).

## Library-scoped refreshes (user request after the Phase 13 milestone)

- `ScanCoordinator` keeps a full-scan flag apart from the request
  counter: `request_scan`, the interval and the library monitor ask for
  a full scan; `request_refresh` only wakes the loop, and such a scan
  covers just the libraries holding the refreshed items (all of them for
  the root, a user root or an item not found).
- Test: two libraries, an item refresh leaves the other library
  unscanned (sabotage-checked).

## Parallel library scans (audit, after the Phase 13 milestone)

- jf-library `IoPermits`: one budget of file operations per scan,
  shared by every library scanned at once; the walk, NFO reads, image
  reads and probes take their permits from it (`WalkOptions.permits`,
  `ScanSettings.permits`, `LocalMetadataOptions.permits`,
  `ProbeOptions.permits` replace the per-stage `parallelism`).
- `ScanCoordinator` scans libraries side by side, up to
  `ScanConfig.parallelism` at once, each as its own task
  (`LibraryScan`); the progress map is shared with them.
- A library's media folders are walked concurrently; the CPU-bound build
  and key assignment run in `cpu_bound` (`block_in_place` on a
  multi-threaded runtime).
- Benchmark `unchanged_rescan_side_by_side` (docs/performance.md): 0.98 s
  median against 1.25 s one after another on 2 CPUs.
- Test fix: `presets_change_at_segment_boundaries` takes its job
  reference while the first segments are served; under the full suite's
  load on 2 CPUs the job list could be empty by the end of the loop.

## Style and modularity audit (after the Phase 13 milestone)

- STYLE.md's review-only rules checked across every crate with scripts:
  - nested `use` braces split (jf-model's manual types and tests, one in
    jf-api);
  - free functions called through their module (`routing::on` in every
    route table, crate helpers such as `bit_reader::unescape_nal`,
    `jf_core::md5_guid`; test helpers as `common::get`, unit-test
    targets as `super::name`);
  - non-leaf modules hold no code: jf-probe's entry points moved to
    `file_probe.rs`, jf-server's `UnixSocketPeer` to its own file, and
    jf-api's test helpers split into `common/fixture.rs`, `requests.rs`
    and `media_files.rs`.
- Oversized files split along their seams:
  - jf-media `EncoderPreset` (`encoder_preset.rs`) and
    `VideoEncodingSettings` with `ToneMapping` and `DeinterlaceMethod`
    (`video_encoding_settings.rs`) out of `video_arguments.rs`;
  - the bit-rate helpers out of `encoding_job.rs` into
    `encoding_bitrates.rs`;
  - jf-api `hls_transcode.rs` (844 lines) split into `HlsFiles`
    (`hls_files.rs`), `WorkerLogs` (`worker_logs.rs`) and the
    segment-parallel plan (`hls_parallel_plan.rs`).
- Checked and left: files named after a function rather than a type are
  function modules; the five traits serve `dyn` or generic code; no long
  combinator chains or untyped `.into()`/`.parse()` were found.

## P14.1a WebSocket

- jf-api `handle_web_socket` (layered by jf-server inside the client
  origin): Jellyfin's `WebSocketHandlerMiddleware` on any path, 403
  without a valid token; `web_socket_connection` binds the caller's
  session, sends `ForceKeepAlive` (60) at once and after 45 silent
  seconds, answers `KeepAlive`, stops watching after 60; `InboundMessage`
  parses client messages as Jellyfin's lenient JSON options do.
- `SessionSockets` (in `AppState`): the open sockets per session,
  sending to the one that received data last; `SessionRegistry::
  set_controller` sets `IsActive` and the media and remote control flags
  while a socket is open and ends the session with its last socket.
- jf-server tests over a real connection (tokio-tungstenite 0.29.0 as a
  dev-dependency): refusal, keep-alive, the bound session's flags,
  sending, the session ending (sabotage-checked).

## P14.1b1 Session list listener

- jf-api `SessionsListener` (Jellyfin's `SessionInfoWebSocketListener`):
  `SessionsStart`/`Stop` from the socket, lists sent on session events
  (forced for start, end and capabilities; activity only past the
  subscriber's interval), filtered for non-administrators.
- `SessionRegistry::log_activity` reports `SessionEvent::Started` or
  `Activity` (more than 10 seconds since the last request);
  `end_device_sessions` and a socket's close report `Ended`; the
  capability routes `CapabilitiesChanged`; `session_events::publish`
  hands them to the listener. `SessionSockets::send_to` sends to one
  socket.
- PLAN: P14.1b split into b1 to b3; P14.2b (hide a series from Continue
  Watching and Next Up until played again), P14.2c (played once past
  the end credits) and the matching jf-web items added at the user's
  request.

## P14.1b2 UserDataChanged and LibraryChanged

- jf-api `ChangeBatcher` (a batch due a set time after its latest
  change, like the notifiers' timers), `UserDataNotifier` (500 ms; user
  data saves from the played, favourite, rating, `UserData` and playback
  routes, progress left out) and `LibraryChangeNotifier`
  (`LibraryUpdateDuration`; per user, visibility-filtered ids).
  `run_change_notifications` sends their batches; jf-server spawns it
  next to the scan loop.
- jf-library `ScanReport::changes` (`LibraryChanges`: added, changed and
  removed items with their folders) and `ScanConfig::change_hook`
  (`ChangeHook`), run after each library scan that changed items.
- The played routes mark items (`marked_items`, a `Played` enum instead
  of a bool); `SessionRegistry` finds a user's sessions and the primary
  users; `session_events::send_to_user`.
- Fixed a race in the P14.1b1 session list test (capabilities posted
  before the server had read `SessionsStop`).

## P14.1b3 RefreshProgress and the stop notice

- jf-library `ProgressHook` (`ScanProgress`: started, advanced, completed
  per library), run by the scan coordinator around each library scan.
- jf-api `RefreshProgressNotifier`: the steps go through a channel to a
  task that tracks active refreshes and the once-a-second limit
  (`RefreshTracker`, unit tested) and sends `RefreshProgress` to the
  sessions administrators are in.
- `ServerRestarting`/`ServerShuttingDown` to every session when the
  server's shutdown token is cancelled, then every socket closes
  (`SessionSockets::close_all`, an `Outgoing` enum on the socket queue).
- `run_change_notifications` became `run_server_notifications`.
- The socket tests wait for `ForceKeepAlive` (sent once the socket is
  bound to its session) before causing events, a race seen under load.

## P14.2a1 Playback reports on the session

- PLAN: P14.2 split into a1 (reports on the session), a2 (automatic
  progress, idle check, viewing) and a3 (remote control).
- jf-api `session_playback`: `update_now_playing` (`NowPlayingItem` from
  `GetItemInfo`'s field set with the source's streams and run time,
  `PlayState`, queue and full queue items, check-in and pause dates) and
  `stop` (`RemoveNowPlayingItem`).
- The report routes find the caller's session, validate the play method
  against open transcoding jobs (`HlsJobs::has_play_session` too),
  apply user data to every user of the session and publish
  `PlaybackStarted`/`PlaybackProgress`/`PlaybackStopped`; the legacy
  query forms build full reports. `SessionRegistry::get`/`update`.

## P14.2a2 Automatic progress, idle playback, now viewing

- jf-api `AutomaticProgress`: a one-second clock task per playing
  session (`next_position` unit tested) applying automated progress
  (`session_playback::report_automatic`: no check-in, no user data, a
  transcoding job ping, `SessionEvent::AutomatedProgress`, due-only
  lists). Reports restart it, stops end it.
- `session_playback::end_playback` is the stop flow shared by stop
  reports and `run_idle_playback_check` (every 5 minutes; jf-server
  spawns it). The per-user report logic moved to `playback_user_data`.
- `POST /Sessions/Viewing` (`session_control_routes`, where remote
  control joins next).
- The P14.2a2 prompt said "every 10 seconds"; Jellyfin's timer runs every
  second and adds one second, which is what we do.

## P14.2a3a Remote control commands

- PLAN: P14.2a3 split into a3a (commands) and a3b (`Play`).
- jf-api `remote_control` (playstate, general and message commands to a
  session's latest socket) and their routes in `session_control_routes`:
  `/Playing/{command}`, `/Command/{command}`, `/System/{command}`,
  `/Command`, `/Message`.
- `playback_checks` (was `idle_playback`): the idle check and the
  `InactiveSessionThreshold` stop; jf-server spawns `run_playback_checks`.

## P14.2a3b The remote Play command

- jf-api `play_command::send_play` (`SendPlayCommand`): item expansion
  (by-name tagged items, folder contents, instant mix, shuffle), the
  media playback check and next-episode autoplay, reusing
  `instant_mix_routes::mix_from`, `tv_shows_routes::user_series_episodes`
  and `tv_shows_routes::shuffle`; the route in `session_control_routes`.
- The jf-api test fixture exposes the session registry and sockets, so
  tests attach a channel as a session's socket (`jf_api::Outgoing`).

## P14.2b Hide from Continue Watching and Next Up (ADR 0026)

- The user's request: a "stop tracking" mark per user on a series or
  video. jf-db migration 0027 (`hidden_resume_items`),
  `HiddenResumeRepository`, `ItemQuery::hidden_by` (an SQL filter, so
  resume paging stays right).
- jf-api `hidden_resume_routes` (`/rs/Users/{userId}/Items/Hidden`,
  `.../{itemId}/Hidden` POST/DELETE) in `RS_ROUTE_TABLES`; resume and
  next-up leave marked items out; a playback start clears the marks
  (`playback_user_data`); switch `HiddenResumeItems`.

## P14.2c Played by end credits (ADR 0027)

- The user's request: anime with long endings stopped at the ending now
  count as played. jf-core `ending_start`/`is_ending_name` (names from
  real releases: ED, Ending, Closing, Outro, Credits; only after the
  middle), applied to stop reports in `playback_user_data`
  (`played_by_credits`), switch `PlayedByEndCredits`. Media segments do
  not exist yet; noted in the ADR.

## P14.3a Scheduled task framework

- PLAN: P14.3 split into a (framework), b (events, activity log), c
  (maintenance and splashscreen tasks).
- jf-api `ScheduledTask` (trait), `TaskWorker` (state, triggers and last
  result in Jellyfin's files and ids), `TaskTrigger` (daily, weekly,
  interval, startup timing; unit tested), `TaskManager` (execute, queue,
  trigger loops; `run_scheduled_tasks`, spawned by jf-server),
  `/ScheduledTasks` routes, and `LibraryScanTask` ("Scan Media Library").
- jf-library `ScanCoordinator::run` takes an optional interval (none in
  the server: the task schedules scans) and reports `scan_progress`.

## P14.3b1 Task events over the WebSocket

- jf-api `PeriodicSubscribers` (the subscription half of Jellyfin's
  `BasePeriodicWebSocketListener`, now under `SessionsListener` too),
  `ScheduledTasksListener` (`ScheduledTasksInfoStart`/`Stop`),
  `ScheduledTaskEnded` to administrators (`session_events::
  send_to_admins`, shared with refresh progress). PLAN: P14.3b split
  into b1 to b3.

## P14.3b2 The activity log

- jf-db migration 0028 (`activity_log`), `ActivityLogRepository` (create,
  page newest first with count, clean by age).
- jf-api `add_activity` (stores, then cues the listener),
  `ActivityLogListener` (`ActivityLogEntryStart`/`Stop`, administrators
  and API keys), `GET /System/ActivityLog/Entries`. Entries from events
  come in P14.3b3. `AppState::new` builds its task list in
  `scheduled_tasks` (function length).

## P14.3b3 Activity log entries

- jf-api `activity_entries` (Jellyfin's event consumers: names from the
  localized phrases, types, overviews, severities; the running-time
  wording), hooked into session start and end, logins (jf-auth
  `LoginError::LockedOut` for the attempt that disables an account),
  playback start and stop (`session_playback::log_playback`), task
  failures and user changes. `SessionRegistry::end_device_sessions`
  returns the ended sessions.

## P14.3c1 Maintenance tasks; scan timing in the logs

- jf-api `FileCleanupTask` (transcode, cache and log folders) and
  `ActivityLogCleanupTask`, with Jellyfin's ids, keys, phrases and
  triggers; `ScheduledTask::description` (the log task fills in its
  retention days), so `TaskWorker::info` takes the server configuration.
  PLAN: P14.3c split into c1 (maintenance) and c2 (splashscreen).
- The user asked for scan timings in the logs: each library scan logs
  "Scanned library <name>: <files> files (<probed> probed) in <s> s"
  (with items, rows written, removals and files per second as fields),
  the by-name refresh its seconds, and the whole scan "Library scan
  finished: <n> libraries in <s> s". jf-library `ScanReport` gains
  `files` and `probed`.

## P14.3c2 Splashscreen task

- jf-images `SplashscreenBuilder` (Jellyfin's wall: six rows of 360-high
  tiles, the poster/backdrop pattern, random row starts, unreadable files
  skipped) and `Perspective` (Jellyfin's `Transform3D` matrix, drawn by
  inverse mapping with bilinear sampling of a 2×2-averaged mip chain, so
  the shrunk far side does not alias as Skia's nearest-pixel draw does).
  The PNG is written to a `.partial` file and renamed.
- jf-api `SplashscreenTask` (hidden, Jellyfin's `SplashscreenPostScanTask`
  id): the query Jellyfin runs (30 random movies and series rated at
  most 10, Primary, then Thumb or Backdrop), drawn on a blocking thread;
  too few images log a line and keep the old file rather than failing
  (no activity entry after every scan of an empty server).
- Post-scan tasks: `ScheduledTask::runs_after_library_scans`; jf-library
  `ScanCoordinator::subscribe_full_scans` counts full scans that finish
  without error, and `run_scheduled_tasks` queues those tasks on each.
- jf-db `ItemQuery::image_types` (`ImageTypes`), now also applied to the
  `/Items` `imageTypes` filter.

## P14.3c3 Log archive (user request)

- ADR 0028, switch `LogArchive` (on) and `LogArchiveMaxMegabytes` (0, no
  limit) in `extensions.toml`. jf-api `LogArchive`: per log a skippable
  frame with a JSON header and a level-19 zstd frame, appended to
  `<log>/archive.log.zst`; a damaged end is cut off on the next append, a
  log archived already is only deleted, `trim` rewrites the archive
  without its oldest logs. "Clean Log Directory" archives `.log`/`.txt`
  files directly in the log folder (others are deleted; the archive is
  never aged out); the logger stops pruning its daily files when the
  switch is on (jf-server `LogPruning`). `/System/Logs` lists archived
  logs and `/System/Logs/Log` serves them decompressed.
- New dependency: `zstd` 0.14.5 (BSD-3-Clause; builds the bundled C
  libzstd through zstd-sys with the system C compiler).

## P14.4a Configuration routes

- PLAN: P14.4 split into a (configuration), b (environment), c (small
  leftovers: configuration pages, client logs, `DisplayContent`, forgot
  password) and d (backup); Devices was already done.
- jf-api `configuration_routes` (the six `ConfigurationController`
  operations plus a hidden `GET /System/Configuration/Branding`, because
  ASP.NET picks routes by method before the literal segment and axum
  does not), `named_configuration` (network, encoding, branding,
  metadata, xbmcmetadata, subtitles, livetv, database; `<key>.toml` via
  `ConfigStore::named`/`save_named`), `json_overlay` (bodies over the
  constructor defaults, as `System.Text.Json` fills a new object) and the
  constructor defaults in `config_defaults`. Saves check new cache,
  metadata and transcode folders and refuse a new encoder path, as
  Jellyfin does.

## P14.4b Environment routes

- jf-api `environment_routes`: folder contents (symbolic links typed as
  their targets, an approximation of .NET's culture sort), drives from
  `/proc/self/mounts` filtered by .NET's drive types, `GetDirectoryName`
  for the parent path, path validation with the write probe, the empty
  network shares and default browser.

## P14.4c Admin leftovers

- jf-api `dashboard_routes` (no plugin pages), `client_log_routes`
  (uploads into the log folder, Jellyfin's file name, size limit and
  switch), `DisplayContent` in `session_control_routes`,
  `forgot_password_routes` and `password_reset` (Jellyfin's PIN files in
  the data folder; wrong PINs go through the login throttle, our
  deviation).
- jf-server's path rewrite now also canonicalizes paths under `/web/`
  (only API templates can match, so files keep their own case), so
  `/web/ConfigurationPages` matches in any case as in ASP.NET.

## P14.4d1 Backups: create, list, read

- ADR 0029 (Jellyfin's routes, file names and manifest; our content:
  tables as PostgreSQL `COPY` text from one snapshot, configuration and
  data folders). PLAN: P14.4d split into d1 and d2.
- jf-db `TableExport` (`Database::begin_export`: repeatable-read
  read-only transaction, table list, migrations, `COPY ... TO STDOUT`
  into an async writer). jf-api `backup_archive` (staging folder for the
  tables, the zip written on a blocking thread and renamed, Jellyfin's
  5 GiB check) and `backup_routes` (`GET /Backup`, `POST /Backup/Create`,
  `GET /Backup/Manifest`).
- New dependencies: `zip` 9.9.0 (MIT; deflate through flate2 and
  zlib-rs only) and `futures-util` in jf-db (with tokio, now a normal
  dependency there).

## P14.4d2 Backup restore

- jf-db `TableImport` (`Database::begin_import`: one transaction, every
  table truncated with `RESTART IDENTITY CASCADE`, `COPY ... FROM STDIN`
  per table in foreign-key order, identity and serial sequences set past
  the rows, then commit) and `Database::applied_migrations`.
- jf-api `backup_restore` (archive checks, the `.restore-pending` record,
  extraction of `Config/`, `Data/`, `Metadata/` and the tables, the
  import) and `POST /Backup/Restore`; jf-server restores before building
  the app state and reads the configuration again. Phase 14 is done.

## Integration tests merged (user approved)

- Every crate's `tests/*.rs` moved to `tests/integration/<name>.rs` under
  one `tests/integration/main.rs` (`mod common;` became `use
  crate::common;`; the Unix-only listener tests keep `#[cfg(unix)]` on
  their module). Each file had been a separate program linking the whole
  dependency tree: ~146 programs and about 45 GB of debug output became
  10 programs and under 10 GB, and the full checks link much faster.
  `xtask api-coverage` runs `--test integration
  route_tables::api_coverage_document_is_current`; AGENTS.md notes the
  layout.

## P14.5 Live TV and plugin channels out of scope (user request)

- ADR 0030. jf-api `live_tv_routes`, `live_tv_setup_routes`,
  `channels_routes`: all 41 LiveTv and 5 Channels operations, answering as
  a Jellyfin with only its built-in service and no tuner types, guide
  providers or channel plugins (read from LiveTvManager, GuideManager,
  TunerHostManager, ListingsManager and ChannelManager); 404 where
  Jellyfin would fail with 500, reach Schedules Direct or delete an
  arbitrary library item. `ApiRoute::new` for tables of short rows. PLAN:
  P14.5; Live TV removed from Phase 19.

## P15.1 Skip segments from chapter names

- PLAN: Phase 15 rewritten with the user (2026-12-07): P15.1–P15.2 skip
  segments on the server, then the client (P15.3 prototype onwards) with
  the music redesign (P15.10), home and navigation comfort (P15.11) and
  the community quality-of-life items (P15.9 skip prompt, subtitle
  styling, chapter navigation; P15.12 multi-select, episode sleep timer,
  spoiler protection); later items listed after M5.
- ADR 0031. jf-core `chapter_segments`/`kind_of` (opening, ending,
  recap, preview names; halves of the run time; joined neighbours).
  jf-api `media_segments_routes` (`GET /MediaSegments/{itemId}`,
  extension `ChapterSegments`, provider "Chapter Names" honouring
  `DisabledMediaSegmentProviders`).

## P15.2 Skip segments from audio

- ADR 0031 P15.2 section. jf-media `audio_fingerprint` (ffmpeg's
  chromaprint muxer, raw points of the first or last part),
  `fingerprint_match` (alignments voted by identical points, runs of
  points within 6 bits where most neighbours match, 3.5 s gaps bridged),
  `season_segments` (each episode's longest shared opening and ending
  with any other episode of the season, end moved on by 1.5 s for the
  classifier span; `snap_to_keyframe` within 1.5 s).
- jf-db migration 0029 `segment_analysis`; `MediaSegmentRepository`
  (`of_item`, `replace` only when changed, `season_episodes`,
  `analysed`, `mark_analysed`); jf-core `SegmentKind::from_name`.
- jf-api `segment_detection` (seasons with new or changed episodes, the
  first and last quarter up to 10 minutes, provider "Audio Fingerprint"
  honouring `DisabledMediaSegmentProviders`), Jellyfin's
  `MediaSegmentExtractionTask` ("Media Segment Scan", 12 hours, also
  after full scans), extension `AudioSegments`; `GET /MediaSegments`
  merges stored audio segments, chapter names winning per type.
- Tests generate episodes from lavfi tunes; own tunes use distinct pitch
  classes, as chromaprint folds octaves and matches stationary noise.

## P15.3a Web client layout

- ADR 0032; PLAN splits P15.3 into a (layout) and b (details, player,
  measurements). `jf-web` is now a library: feature `ssr` (pages,
  `web_router`, `ApiClient` calling the API router in process with the
  browser's token and request extensions, `Caller` from the `jf_token`
  and `jf_device` cookies, sign-in and sign-out forms, the home page of
  libraries, a library's poster grid) and feature `hydrate` (the WASM
  entry). Island `PosterGrid` (card size slider around server-rendered
  cards). Trunk files removed.
- `cargo xtask web-build [--dev]`: `cargo rustc --crate-type cdylib` for
  wasm32, wasm-bindgen `--target web`, wasm-opt when installed; output
  `crates/jf-web/site/pkg/` (gitignored). jf-server nests the router
  (`WebFolders`, `--web-site-dir`/`JF_WEB_SITE_DIR`).
- Installed wasm-bindgen-cli 0.2.130 (cargo install) and puppeteer-core in
  a scratch folder for browser checks. Release package without wasm-opt:
  356 KB WASM, 32 KB JS (uncompressed).
- AGENTS.md: the wasm32 `hydrate` clippy joins the pre-commit checks.

## P15.3b Item page, player island, measurements

- jf-web `item_page` (`/rs/web/item/{id}`: poster, year, run time,
  rating, genres, overview; folders redirect to their contents) and the
  `VideoPlayer` island (`<video>` on the static stream with `api_key`,
  resume from user data, `/Sessions/Playing`, progress every 10 s and on
  pause, stop on end or page hide with a keep-alive fetch). Cards link to
  item pages.
- Profile `wasm-release` (size first, LTO, abort) for `web-build`;
  binaryen's `wasm-opt` from npm (scratch folder) for the measurements.
- ADR 0032 records the measurements (headless Chrome, Lighthouse mobile
  throttling, release server): see its table.

## Rust 1.100 minimum (user request)

- Workspace `rust-version = "1.100"`, inherited by every crate: the
  oldest supported compiler, raised to the latest stable from time to
  time. The container's rustup default moved from 1.99.1 to stable
  (1.100.1); one new clippy finding fixed (a redundant clone in a
  jf-naming test).
- PLAN P15.4: the web client moves to `/web/`, replacing jellyfin-web
  (user decision 2026-12-07).

## P15.4a The web client at /web/

- PLAN splits P15.4 into a (address), b (theme and shell), c (strings),
  d (islands router, service worker). The client serves `/web/` in
  jellyfin-web's place (user decision): jf-server's static web serving
  is gone, `--webdir` (default `crates/jf-web/site`) is the client's
  site folder, `--web-site-dir` and `WebFolders` removed.
- `jf_web::BasePath`: request_rewrite hands the server's `BaseUrl` to the
  pages; links are relative to `<base href>`, redirects, the cookie path
  and the island loader root carry it. Unauthorized pages mark their
  response (`NeedsSignIn`) and the router's layer redirects with the base
  URL.
- `/web/index.html` redirects home; jellyfin-web hash routes from old
  bookmarks (`#/details?id=`, `?parentId=`) are rewritten by a small
  script on the home page. `/web/robots.txt` (no crawling) and our own
  icon (`/web/favicon.svg`). Pages send `Cache-Control: private,
  no-cache`.
- Fixed `web-build` reading the plain release output: the `wasm-release`
  package is 158 KB (69 KB gzip), not 254 KB; ADR 0032's table measured
  again.
- PLAN P15.9: hand playback to the desktop apps' MPV player when our
  client runs inside them (user request).

## P15.4b Theme and app shell

- jf-web `asset` (theme, icon sprite, logo under `/web/assets/` with a
  content hash, immutable caching; the theme inlined until the browser
  has it, then linked via the `jf_theme` cookie), `icon` (our own sprite:
  menu, home, film, tv, music, folder, sign-out), `shell_data` (user and
  libraries per page, `Section`), `app_shell` (top bar with drawer
  button, logo and user menu; the library drawer as a popover, a sidebar
  from 1100 px; no script), `library_tile` (home page tiles), `item_hero`
  (backdrop faded into the page, poster, facts, genre pills, overview).
- Theme: dark, accent gradient, hover lift and play badge on cards (CSS
  only), animated popovers, styled sign-in, reduced-motion respected.
- Demo library posters and backdrops are ffmpeg gradients (scratch).
  First paint on the throttled mobile link 252–284 ms cold (ADR 0032).

## P15.4c Strings

- Cloned jellyfin-web v10.11.11 into `reference/web` (gitignored).
  `scripts/gen-web-strings.py` copies the keys in
  `crates/jf-web/strings/keys.txt` (12 so far) from its translations into
  `crates/jf-web/strings/<language>.json` (79 languages with any of them)
  and `translation_table.rs`.
- jf-web `translations` (`Translations::choose`: the `jf_language`
  cookie, then `Accept-Language` by weight, each exact then by base
  language as jellyfin-web's `loadTranslation`, else en-us; missing
  strings fall back to en-us, then the key; `dir="rtl"` for ar, fa, ur,
  he). The shell provides it as Leptos context; every page string comes
  from it (the poster grid island gets its label as a prop).

## P15.4d Navigation and service worker

- ADR 0033: our own page swapper (`assets/navigation.js`) instead of
  Leptos's islands router: links and GET forms below `web/` swap
  `<main id="content">`, the title and the drawer inside a view
  transition; a started player island moves to the dock (`#dock`, a
  corner mini player with open and close buttons) and back to its item's
  page; new islands are hydrated, the island loader run when the first
  page had none.
- Service worker at `web/sw.js` (versioned by the assets,
  `Service-Worker-Allowed` = base URL): assets cache first, package
  network first, tagged images cache first (400), pages network first
  (30, cleared on sign-out). Checked in headless Chrome: a video keeps
  playing across three navigations and history, islands hydrate after
  navigation, a visited library opens offline.

## P15.5 Data layer and sign-in details

- jf-web `browser_api` (`BrowserApi::post_and_forget`, keep-alive
  delivery; web-sys `fetch` with wasm-bindgen-futures, no gloo-net) and
  `playback_report` (the player's reports with Jellyfin's field names):
  sending `jf-model`'s playback DTOs from the island grew the WASM
  package from 158 KB to 217 KB, the lean struct keeps it at 160 KB
  (69 KB gzip).
- Sign-in: the redirect to the sign-in page carries `?next=` (GET pages),
  the form passes it on, `BasePath::return_to` accepts only paths below
  `/web/`. `quick_connect_page`: `/web/login/quick-connect` initiates,
  keeps the secret in the `jf_quick_connect` cookie, shows the code and
  reloads every 5 s until approved, then signs in; shown on the sign-in
  page when `/QuickConnect/Enabled`. Five Quick Connect strings added.
  `caller::cookie_header` shared.

## P15.6a Home sections

- PLAN splits P15.6 into a (sections), b (images), c (compression and
  caching), d (live refresh).
- jf-web `home_sections` (jellyfin-web's queries, loaded in parallel with
  futures-util: Continue Watching for videos, Next Up, Latest per
  library except playlists, live TV, box sets, folders and the user's
  `LatestItemsExcludes`), `home_rows`, `item_row` (scrolling rows with
  scroll snap), `wide_card` (landscape card, series name and
  "S1:E2 · name" for episodes, progress bar), `item_image` (portrait and
  landscape picks as jellyfin-web's cards: own thumb/backdrop, parent's,
  series'). Poster cards show the played check, the unplayed count and
  progress. Five strings added.
- Demo: a "Shows" library (one series, four episodes) and a 7-minute
  movie with a resume point (resume needs 5 minutes of run time).

## P15.6b Card images

- jf-web `item_image` (`CardImage`: address, `srcset` of widths, the
  placeholder colour; `portrait`, `landscape`, `backdrop`), `card_picture`
  (`CardPicture` with size sets for posters, wide cards, the item poster
  and backdrops; lazy loading for cards) and `blurhash`
  (`average_colour`: the DC component). Chrome 158 loads the 270-pixel
  poster at 1x and the 540 at 2x, as JPEG XL (it advertises
  `image/jxl`). No `<picture>`: the server negotiates the format.

## P15.6c Compression and page revalidation

- jf-server `compression` (tower-http `CompressionLayer`, zstd/Brotli/gzip
  with a predicate: text, JSON, XML, JavaScript, WebAssembly, SVG, HLS
  playlists, at least 512 bytes, never 206 or media); tower-http feature
  `compression-zstd`. jf-web `page_etag` (weak ETag from the page's
  FNV-1a, 304 on `If-None-Match`).
- Throttled mobile link: the 300-poster page's HTML 109 → 24 KB, the
  WASM 158 → 75 KB, islands live 1.4 s → 0.53 s (ADR 0032).

## P15.6d Live home page

- The home page carries `data-live-socket`; `navigation.js` keeps one
  WebSocket for such pages (keep-alive as asked by `ForceKeepAlive`) and
  swaps the page in place 2 s after `UserDataChanged` or
  `LibraryChanged`. Checked in Chrome: marking the resumed movie played
  from another device removes Continue Watching without a reload.
- P15.6 is done.

## P15.7a Library views

- PLAN splits P15.7 into a (views) and b (genres, artists).
- jf-web `library_view` (tabs per library type with jellyfin-web's sort
  options from `SortButton.tsx`: movies, favourites, collections; shows,
  favourites; albums, favourites; plain folders; the status filters),
  `library_query` (`LibraryQuery` from `?tab=&sort=&order=&filter=
  &letter=&start=`, unknown values fall back; the `/Items` query with
  `SortBy=X,SortName`, `NameStartsWith` / `NameLessThan=A`; links carry
  the page path since `<base href>` is the server root),
  `library_toolbar` (tabs, the view form with `data-autosubmit`,
  `AlphabetPicker`), `pager` ("1-100 of 300", previous/next). Pages of
  100; cards use `content-visibility: auto`. 35 strings added.
- `navigation.js` submits `data-autosubmit` forms on change and marks the
  page `scripted` (the form's OK button is for script-free browsers).

## P15.7b Genres and album artists

- `library_view::TabKind` (items, genres, album artists): a Genres tab
  for movies, shows and albums (`/Genres` with the main item type), an
  Artists tab for music (`/Artists/AlbumArtists`). Genre tiles
  (`genre_tile`) open the first tab with `genre=` (`GenreIds`); artist
  cards open the albums tab with `artist=` (`AlbumArtistIds`); ids are
  checked; a chip with the genre's or artist's name clears the filter;
  the view form keeps it. `PosterCard` takes a link of its own.
- Demo movies got NFO files with genres. P15.7 is done.

## P15.8a Movie and video details pages

- PLAN splits P15.8 into a (movies and videos), b (TV), c (music) and d
  (people, genres, studios, collections).
- Server: the similar items routes (`jf_api::similar_items_routes`, six
  paths, `GetSimilarItems` of 10.11: random items of the kind sharing a
  genre and, when tagged, a tag; none for episodes and by-name items
  other than artists).
- jf-web: `item_hero` (logo or name, original title, facts as
  jellyfin-web's `getDisplayDuration` and primary media info: year, run
  time, boxed parental rating, stars, critic percent), `item_actions`
  (play or resume, played and favourite toggles as POST forms with
  `aria-pressed`; `canMarkPlayed`), `user_data_change` (`POST
  /web/item/{id}/played` and `/favorite`: the stock API calls, a 303 to
  the page or a `next` below `/web/`, cross-site posts refused),
  `item_details` (tagline, overview, genres/directors/writers/studios
  as links, tags, http(s) provider links), `person_card` (photo or
  initials, "as Role" or the credit kind as cardBuilder words it),
  `item_sections` (special features, more like this in parallel). 39
  strings added; play, check, heart and link icons.
- `navigation.js`: `data-in-place` POST forms are sent and the returned
  page swapped in without a transition (it would swallow clicks); the
  play button starts the page's player; media parsed in the fetched
  document is loaded again after a swap (Chrome refuses it there).
- Fix: pages passed their request's extensions to the API after
  routing, so the page route's path parameter reached API routes with a
  `Path` extractor (500). jf-server keeps a copy from before routing
  (`jf_web::keep_api_extensions`, docs/pitfalls.md).
- Demo: NFO cast and crew with invented names and generated portraits
  (`.agent-tmp/web/demo-cast.py`), two special features for Heat.

## P15.8b TV details pages

- Series and seasons open as item pages (`jf_web::item_link`: other
  folders still list their contents until P15.8c/d); cards follow.
- Series pages: next up (`/Shows/NextUp?SeriesId=`), seasons as a grid
  with the years their episodes aired, directors and writers gathered
  from the episodes (`episode_credits::EpisodeCredits`: most episodes
  first, at most 8) when the series has none of its own.
- Season pages: the series as a link (its logo when it has one), the
  episode list (`episode_list`: still, "2. Name", run time and year,
  overview clamped, a played toggle returning to the season via
  `next`), the episodes' directors and writers.
- Episode pages: series and season links above "2. Name", the still in
  place of the poster, the series' backdrop, "More from Season 1" with
  the episodes' own stills (`wide_card::CardArt::Own`).
- `item_name::display_name` (jellyfin-web's `getDisplayName`: "S1:E2 -
  Name", "2. Name", "Special - Name"), now also on wide cards;
  `item_sections` loads the TV lists (`tv_rows::TvLists`, `TvRows`).
- Measured: a 500-episode series page in 70-90 ms with its crew read
  from all episodes (docs/performance.md), so no `/rs/` route.
- Demo: Night Shift has two seasons with episode NFOs, stills and
  guest stars (`.agent-tmp/web/demo-tv.py`); "Long Run" has 500 episodes.

## P15.8c Music details pages

- Albums and artists open as item pages (`item_link`).
- Album pages: album artists as links under the name, "x songs", the
  track list (`track_list`: grouped by disc when there are several or
  the first is not disc 1, number, name, length as `getDisplayRunningTime`,
  artists when any track's differ from the album's, played tracks
  ticked), more from the first album artist (other albums, newest
  first), similar albums by other artists (`ExcludeArtistIds`).
- Artist pages: their albums by date and the albums they appear on
  (`ContributingArtistIds`), similar artists (`music_rows::MusicRows`,
  `item_sections::load_music`).
- Track pages: album artists and the album as links, the album's cover,
  more from the artist, similar tracks; no player yet (P15.10).
- Cards without pictures are square for music.
- Found: our scans do not give folders values from their children
  (album years and lengths); PLAN P15.8e.
- Demo: a music library of generated tagged FLAC tones with covers, a
  two-disc album and a various-artists compilation
  (`.agent-tmp/web/demo-music.py`).

## P15.8d Person, genre, studio and collection pages

- Collections open as item pages (`item_link`); people, genres and
  studios already did (they are not folders).
- `item_groups`: a person's, genre's or studio's items by type as
  `itemsByName` asks for them (artists for music genres, movies, shows,
  episodes, trailers, albums, music videos; `PersonIds`, `GenreIds`,
  `StudioIds`; its limits and sorts; empty sections left out; no "More"
  link yet), and a collection's children grouped by type in
  `renderCollectionItems`' order.
- Person pages: born (with the age while alive), died (with the age at
  death) and birthplace as facts, dates as `YYYY-MM-DD` (jellyfin-web
  uses the browser's locale); the biography as the overview.
- Demo: a person's biography and birth data (metadata editor), a
  collection "Night Heists" (the demo user may now manage collections).

## P15.8e Folder values from their children

- `jf_library::build::children_values` (Jellyfin's
  `UpdateMetadataFromChildren` and the per-type services): albums take
  run time, premiere date and year, genres, studios, name, artists and
  album artists (most frequent first) from their tracks; artist folders
  run time and genres; seasons premiere date and year; series the date
  media was last added. Locks respected. Applied in every library scan
  (`update_from_children`), unchanged rescans still write nothing.
- `scan::refresh_linked_folders` after scans: collections take premiere
  date, genres, studios and the least restrictive rating from their
  linked items, playlists run time, genres, studios and rating; only
  changed folders are saved. The collection routes use the same rating
  rule (`build::least_restrictive_rating`).
- Difference: applied every scan, not only after a change
  (docs/wire-format.md).

## P15.9a Playback decisions

- ADR 0034 (the web client's player); PLAN splits P15.9 into a-f.
- jf-web islands: `media_support` (`canPlayType`,
  `MediaSource.isTypeSupported`), `device_profile` (jellyfin-web's
  profile shape for that support: MP4/WebM/Matroska direct play, fMP4
  HLS and progressive audio transcodes, H.264 limits, external WebVTT),
  `playback_info` (the request, the answer's fields we read,
  `PlaybackPlan::choose` as `createStreamInfo`: `stream.{container}?
  Static=true` for direct play or stream, else the transcoding URL).
- `VideoPlayer` starts on demand (backdrop and a play button until then;
  the page's Play button starts it), asks `PlaybackInfo`, plays the file
  or the HLS transcode natively (our loader: P15.9b), resumes, and
  reports the method, source and stream indexes actually used; stopping
  a transcode ends it (`DELETE Videos/ActiveEncodings`).
- `BrowserApi::post_json` and `delete`.
- Checked in headless Chrome: direct play of Matroska H.264 and native
  HLS of an HEVC file (transcoded), the transcode stopped on leaving.
  WASM 222 KB (95 KB gzip), recorded in ADR 0034.

## P15.9b Our MSE loader

- jf-web islands: `hls_playlist` (master's first variant, VOD media
  playlist with `#EXT-X-MAP`, segment start times, relative addresses),
  `fmp4_codecs` (RFC 6381 strings from the init segment's sample
  entries: avc1/avc3, hvc1/hev1, av01, vp09, mp4a with its object type,
  Opus, fLaC, AC-3/E-AC-3), `hls_loader` (MediaSource and one
  SourceBuffer, appends awaited on `updateend`, 30 s ahead, 20 s
  behind, seeks served in segment order, small holes jumped, fetch
  retries up to 8 s apart, end of stream).
- The player uses it for HLS where the browser has no native HLS but
  MSE with fMP4 (`?mse=1` forces it, for testing in Chrome).
- Checked in headless Chrome on a 4-minute HEVC film transcoded to fMP4
  HLS: plays, a seek to 2:30 restarts the transcode and plays on, a
  4-second network drop recovers, the buffer stays bounded (40 segment
  requests in the run, 5 of them retries while offline). WASM 261 KB.

## P15.9c Theatre view and OSD

- jf-web: `player` (`Player`: the playback state behind the island and
  its controls; start resuming or from the beginning, theatre on and
  off, keys, controls that hide after 3 s, stream changes), `player_osd`
  (back and title; seek bar with buffered ranges and chapter marks,
  elapsed and remaining time; play/pause, ±10 s, mute and volume,
  subtitle, audio and speed menus, fullscreen), `playback_session`
  (reporting, moved out of `video_player`). `video_player` is the island
  around them. `playback_info` keeps the source's streams.
- Theatre is a class on the player's frame, set from Rust and removed by
  `navigation.js` when the player docks; docked, the OSD keeps the seek
  bar and play/pause. The page's buttons: "Resume" and "Play from
  beginning" for a resumable item; "Resume" on a started player returns
  it to the theatre view.
- Keys in theatre: space/K, ←/→ 10 s, F, M, Escape (closes a menu, then
  the theatre view).
- An audio or subtitle change asks `PlaybackInfo` again with the stream
  indexes and resumes at the position; a text subtitle delivered apart
  swaps in place. The device profile now carries jellyfin-web's
  `IsSecondaryAudio Equals false` where the browser cannot switch a
  file's audio tracks; where it can, the player enables the track.
- Fixed: islands hydrated by Leptos's own loader (a first page without
  islands) were not marked, so a docked player going back to its page
  was hydrated twice (a panic). jf-web raises `recursion_limit` to 256
  for the item page's view type in release builds.
- Size pass recorded in ADR 0034: hand-written device-profile JSON, an
  erased OSD button and `opt-level = "s"` were measured and dropped.
- Checked in headless Chrome on a new demo film with two audio tracks,
  chapters and an SRT: theatre, keys, chapters, resume at 1:04, start
  over, French (transcoded) and English (direct play) at the same
  position, subtitles off and on, speed, Escape, the dock and back.

## P15.9d Subtitles

- jf-web: `subtitle_track` (`SubtitleTrack`: a hidden `<track>` for a
  subtitle delivered apart, its active cues drawn into the player's
  subtitle layer as the browser's safe cue HTML, cue times shifted for
  an offset) and `subtitles` (`Subtitles`: the layer, the viewer's text
  size kept in local storage, the offset). The first `play()` waits for
  the track to load or fail, at most 4 s (ADR 0021). The subtitle menu
  gains text size and offset; subtitles rise above the controls while
  they show.
- ASS/SSA and image subtitles stay burned in by the server (the profile
  lists WebVTT only, Jellyfin refuses ASS to WebVTT): decision and the
  alternatives weighed in ADR 0034's notes; JASSUB is the upgrade path.
- jf-media: the master playlist's `CODECS` now names the video codec of
  H.264, HEVC and AV1 transcodes (first requested profile, requested or
  default level capped as `NormalizeTranscodingLevel`, now shared with
  the encoder's level option). Without it Chrome's native HLS played
  transcodes with no picture.
- Demo: "Styled Night (2021)" with an embedded ASS and an embedded SubRip
  track. Checked in headless Chrome: the sidecar SRT drawn and held for
  (track at 1.05 s, first frame at 1.2 s), size and offset, ASS burned
  in with its styles, the switch to the embedded SubRip (direct play,
  two lines with italics), the HEVC film transcoded with a picture, the
  dock. WASM 412 KB (178 KB gzip).

## P15.9e Skip segments and Up next

- jf-web: `playback_target` (server side, moved out of `item_page`)
  builds the player's props with the item's media segments (labels
  "Skip {type}" translated) and, for an episode, the next one
  (`adjacentTo`); `ShellData` carries the user's id.
  `segment_skipper` (`SegmentSkipper`: per type a button, automatic
  skipping or nothing, jellyfin-web's local storage key and defaults,
  its 1 s and 3 s minimums, no automatic skip after seeking back in) and
  `up_next` (`UpNext`: shown in the outro or 30-40 s before the end of a
  long episode, counted down to the end). The island shows the skip
  button and the Up next card; the end of an episode plays the next
  unless hidden or docked.
- navigation.js: `data-autoplay` links mark the new page so that its
  player starts once hydrated.
- Demo: Night Shift S01E02 is now 3 minutes with Recap, Opening, Part A,
  Credits and Next Episode chapters. Checked in headless Chrome: no
  button in the recap, "Skip Intro" to 0:40, "Skip Outro" with Up next
  ("Next Episode Playing in 29 Seconds", "3. Graveyard Shift"), Hide,
  Start Now (episode 3 in theatre, picture 1280x720, stop and start
  reported), automatic intro skip, the next episode at the end. WASM
  449 KB (191 KB gzip).

## P15.9f Desktop apps: mpv

- jf-web: `native_player` (`NativePlayer`: detects `window.NativeShell`
  with `window.api`/`apiPromise`, reads the app's device profile,
  connects to `api.player`'s signals, calls `load`, `play`, `pause`,
  `seekTo`, `setVolume`, `setMuted`, `setPlaybackRate`, `stop`).
  `PlaybackInfoRequest` sends our profile or the app's own
  (`RequestProfile`). The player loads the plan in mpv with the audio and
  subtitle track arguments, routes its controls there, takes its state
  and reports from mpv's events, and stops mpv when leaving the theatre
  view or the page (`jf-navigate` from navigation.js). The page turns
  transparent around the controls while mpv draws beneath.
- Open menus sit above the skip button.
- Checked by emulation only (a fake shell in headless Chrome,
  `.agent-tmp/web/native.mjs`): load with the stream URL and track
  arguments, pause, seek, mute, speed, stop on Escape with the reports,
  a transparent page behind the controls; the browser path unchanged
  (osd.mjs, skip.mjs). The app's API comes from its web developers'
  documentation (a fork's copy) and is to be checked in the real app.
  WASM 470 KB (199 KB gzip).

## P15.10a The music player and its bar

- ADR 0035 (one island in the shell, the queue in the browser); PLAN
  splits P15.10 into a-e.
- jf-web: `music_player` (`MusicPlayer` island in the shell's
  `#music-bar`, the bar: cover, title, artists, previous/play/next,
  position, volume), `music_playback` (`MusicPlayback`: `PlaybackInfo`
  per track, `Audio/{id}/stream.{container}`, start/progress/stop
  reports, saving the queue and position), `music_queue` (`MusicQueue`
  in local storage per user, the `jf-music` cookie), `music_entries`
  (the entries pages put on their buttons). `Caller` reads the cookie;
  `ShellData` carries the player's props on music pages and while a
  queue exists, when every page loads the islands. "Play" on albums,
  tracks and artists; a play button on each track row.
- navigation.js adopts the next page's `#music-bar` when the current one
  has no player, and hydrates it with the page's islands.
- `StreamCaller` names the stream path (`Videos` or `Audio`); a merged
  doc comment in `playback_info` separated again.
- Checked in headless Chrome on the demo album (FLAC): play, next, a
  row, navigation keeping the same element playing, a reload restoring
  the bar paused at 0:04 and resuming, a fresh browser adopting the slot
  from home. WASM 524 KB (219 KB gzip).

## P15.10b Now Playing and the queue

- jf-web: `music_now_playing` (`NowPlayingView` above the bar: cover,
  track, artists, album, shuffle and repeat; the queue as plain DOM with
  delegated click and drag-and-drop; the history), `MusicQueue` gains
  insert next, append, remove, move, repeat (off/all/one), shuffle with
  the order kept, a 50-track history and `replace` keeping them;
  `MusicPlayback` gains the queueing modes (`data-music-mode` next/add),
  jump, remove, move, shuffle and repeat, Escape closing the view.
- "⋯" menus with "Play next" and "Add to play queue" beside an album's,
  track's or artist's "Play" and on each track row (`track_list::
  QueueMenu`, a popover anchored to its button); "Play" on playlists
  (`/Playlists/{id}/Items`, folder pages).
- Icons: more, queue, shuffle, repeat, repeat-one, collapse, remove.
- WASM kept to 563 KB (235 KB gzip): a first version at 596 KB passed the
  bar's controls into the view as children and built rows as Leptos
  views; the bar now stays below the view as its controls, the rows are
  plain DOM (pitfalls note).
- Checked in headless Chrome: open, drag the last first, remove, jump,
  shuffle and repeat, Escape, "Play next" from a row's menu, a demo
  playlist (created through the API) playing in its order; the P15.10a
  checks again.

## P15.10c Artist pages and the songs table

- jf-web: `song_table` (`SongTable`: play button, title, artists, album,
  length, plays, date added, the queue menu; sort links in the headers on
  library pages, `LibraryQuery::sorted_by`), the music library's Songs
  tab (`TabKind::Songs`, `SONG_SORTS`), artist pages with top tracks
  (most played, else the first by album) and albums grouped into albums,
  singles and EPs, compilations (`music_rows::AlbumGroup`, rule in ADR
  0035's notes) before "Appears on".
- Strings of our own: `crates/jf-web/strings/own/en-us.json` (keys
  `Rs...`), merged by `scripts/gen-web-strings.py` into English, which
  other languages fall back to.
- Demo: Lumen Drift gains a single ("Glass Static") and a seventh track on
  "Night Cartography". Checked in headless Chrome: the artist's sections
  (top tracks 5, albums 1, singles and EPs 2, appears on 1), playing a top
  track, the Songs tab sorted by title, album (both ways) and plays
  (most first), a row playing from its place, "Add to play queue" from a
  row's menu.
- Seen: jf-media's `the_throttler_pauses_ffmpeg_ahead_of_the_client`
  failed once in the full parallel run (a segment written after the
  pause) and passed alone and in its suite (71/71); timing-dependent
  under load, unrelated to this step.

## P15.10d Gapless, crossfade, endless play, system controls

- jf-web: `music_deck` (`MusicDeck`: two `<audio>` elements, the next
  track preloaded on the standby one and started on `ended`, crossfade
  ramps, the crossfade length kept in the browser), `instant_mix` (the
  queue extended by `/Items/{id}/InstantMix` near its end), `media_session`
  (metadata, state, position and actions through `Reflect`),
  `BrowserApi::get_json`; `MusicPlayback` tags element events, looks
  ahead from `timeupdate`, advances to the preloaded track (also for
  "next"); the Now Playing view's crossfade chip (our own string
  "Crossfade").
- Measured in headless Chrome: 9-15 ms between tracks, the next starting
  at 0.000 s; crossfade 3 s with volumes 0.33/0.67 midway and 1.00 after;
  an Instant Mix taking the queue from 4 to 17 tracks at the album's end,
  played gaplessly; the media session's title, artist, album, artwork and
  state. WASM 583 KB (244 KB gzip).

## P15.10e Music through the desktop apps' mpv

- jf-web: `MusicPlayback` asks `PlaybackInfo` with the app's profile and
  loads each track in mpv (`NativeMedia::kind` "music"), routes play,
  pause, seek, volume and mute there, and takes its events (playing,
  paused, position, duration, finished, error) for the bar, reports, the
  media session, the queue's advance and endless play; mpv stops when the
  page goes. `base_url::absolute` replaces two private copies.
- Checked by emulation only (a fake shell in headless Chrome,
  `.agent-tmp/web/music-native.mjs`): load with the absolute Audio URL and
  kind "music", pause and play, `finished` playing the next track, "next",
  an Instant Mix near the end of the last track (queue 4 to 17), the
  browser deck unused. WASM 587 KB (245 KB gzip).
- PLAN: P15.10f (wasm-split, approved by the user) and P15.9g (an ASS
  renderer of our own on Canvas 2D, the user's choice over JASSUB); ADR
  0034's notes record the decision.

## P15.10f Lazy islands with wasm-split

- `VideoPlayer` and `MusicPlayer` are `#[island(lazy)]`. `cargo xtask
  web-build` links jf-web with `--emit-relocs`, splits the module with
  `wasm-split-cli` (crate `wasm_split_cli_support` 0.2.5, the one
  cargo-leptos 0.3.13 uses with Leptos's `wasm_split_helpers` 0.2.3),
  runs wasm-bindgen on the split main module (`--keep-lld-exports
  --no-demangle`) and wasm-opt on every module; `site/pkg/` is emptied
  first, as chunk names change between builds.
- Release sizes: main 162 KB (69 KB gzip), a chunk shared by both players
  130 KB (64 KB), video 205 KB (83 KB), music 121 KB (51 KB); before, one
  587 KB module (245 KB gzip). The dev build splits too.
- Installed (approved by the user): `cargo install --locked
  wasm_split_cli_support@0.2.5 --features build-binary`.
- Browser checks rerun and passing: music, queue, songs, gapless, Instant
  Mix, music-adopt, music-native, osd, subs, burn, plain-hls, skip, dock2,
  native; `.agent-tmp/web/wasm-loads.mjs` shows a library page fetching
  the main module only and player pages fetching their chunks.

## P15.9g ASS/SSA drawn by our own renderer (part 1)

- jf-api: `GET /Videos/{videoId}/{mediaSourceId}/Attachments/{index}`
  (`attachment_routes`, anonymous as in Jellyfin): the attached file from
  the source's attachment folder, extracted natively when missing; 404
  for `mjpeg`, unknown attachments and items. Integration test with a
  font attached by real ffmpeg.
- jf-web: the browser profile lists ASS and SSA as External unless the
  viewer's `subtitleburnin` asks for burn-in; the plan carries the font
  attachments' addresses. New modules: `ass_color`, `ass_script` (script
  info, styles, events by their `Format:` lines, libass's play
  resolution rules), `ass_tags` (all override tags parsed, libass's name
  order), `ass_text` (runs with their styles, the first `\pos`/`\move`/
  `\an`/`\fad` counting), `ass_layout` (words, wrap styles 0-3,
  alignment, margins, positions), `ass_fonts` (font `name`/`OS/2`
  tables, TTF/OTF/TTC/WOFF), `ass_canvas` (measuring and drawing) and
  `ass_overlay` (the chunk's entry, fonts through FontFace, the drawing
  loop). `Subtitles::show` sends ASS there; a failure reloads with
  burn-in. ADR 0036.
- Checked in headless Chrome with a script using each feature and a
  renamed embedded font (`.agent-tmp/web/ass.mjs`, the test movie in
  /tmp/jfdemo/typeset): frames within a few pixels of libass's burn-in,
  the font registered, direct play kept, and a failed script download
  falling back to burn-in. Chunk 59 KB (29 KB gzip); main module 167 KB
  (71 KB gzip). PLAN split: P15.9h has transforms, rotation, karaoke,
  clips and collisions.

## P15.9h ASS renderer part 2: animation, rotation, karaoke, clips, collisions

- jf-web: `ass_animation` (moves, fades, `\t` resolved per moment with
  its acceleration, karaoke progress and colours, animated clips),
  `ass_transform` (affine maps; libass's shear and rotation order about
  `\org` or the anchor, orthographic), `ass_collisions` (libass-style
  stacking within a layer, places kept while events show). `ass_text`
  keeps each run's rotation, karaoke and transforms and the event's
  origin and clip; `ass_layout` gives the anchor, bounds and shifting;
  `ass_canvas` draws turned runs, karaoke sweeps and clip regions;
  `ass_overlay` resolves, places and draws each frame and skips redraws
  of a paused frame.
- Checked in headless Chrome against libass's burn-in with new lines
  in the test movie (stacked top and bottom lines, karaoke, tilted,
  tipped, turned, sheared, spinning with `\t`, `\org`, `\clip`,
  `\iclip`): same places and stacking; `\frx`/`\fry` lack libass's
  perspective. Other browser checks rerun. Chunk 84 KB (40 KB gzip).

## P15.11a Continue Watching and Next Up card menus

- PLAN: P15.11 split into a (card menus), b (home sections chosen,
  ordered and merged), c (keyboard shortcuts).
- jf-web: `CardMenu` on the home page's wide cards: "Mark played" (the
  existing played form) and "Stop tracking this series" for an episode
  (its series) or "Remove from Continue Watching" (the item), a new
  form route `POST /web/item/{id}/hidden` setting ADR 0026's mark through
  `/rs/Users/{userId}/Items/{itemId}/Hidden`. Both post in place, so the
  page comes back with Next Up on the following episode. No WASM; own
  strings `RsStopTrackingSeries`, `RsRemoveFromContinueWatching`.
- Tests: the home rows test checks the menu and that hiding empties
  Continue Watching; `.agent-tmp/web/card-menu.mjs` in headless Chrome
  (Next Up moved from S1:E4 to S2:E1, then the row went; both undone).

## P15.11b Home screen sections

- jf-web: `HomeLayout` reads and writes jellyfin-web's `homesection0`..
  `homesection9` (`usersettings` display preferences, client `emby`)
  with its defaults and rules, plus our `rsmergeresumenextup`
  (ADR 0037). `HomeSections` loads only the rows the layout shows (new:
  Continue Listening and Reading); `HomeRows` renders them in order,
  with "My Media (small)" as buttons and the merged row in the first of
  Continue Watching and Next Up. New page `/web/settings/home` (GET, and
  a POST form saving through `POST /DisplayPreferences/usersettings`),
  linked from the home page; `SectionOrder`, a lazy island with no view
  of its own, reorders the list by dragging a handle (pointer events) or
  with arrow buttons (3.9 KB chunk; the main module grew 3 KB to 170 KB).
- Tests: `home_sections_follow_the_settings` (default order, saved order,
  stored keys); unit tests for the layout, the form and the merged row;
  `.agent-tmp/web/home-sections.mjs` in headless Chrome (drag, arrow,
  untick, merge, save, reload; settings restored).

## P15.11c Keyboard shortcuts

- jf-web: `player_keys` maps keys to player actions as jellyfin-web's
  video OSD does (plus frame steps, subtitle and audio cycling), with
  unit tests for the mapping, rate steps, chapter targets and track
  cycling; `Player::key` ignores modified keys, keys typed into fields
  and keys while a popover is open. Rewind 10 s and fast-forward 30 s
  (the OSD buttons too), speeds 0.5-2× in jellyfin-web's steps.
  `KeyHelp` lists the keys in a popover on every page (`?`, or the user
  menu, which also links the home screen settings); `navigation.js`
  handles `?` and the keyboard's home-page key. Video chunk +3 KB; main
  module unchanged (171 KB).
- Checked with `.agent-tmp/web/keys.mjs` (every key pressed in headless
  Chrome, with its effect); osd, music, home-sections and wasm-loads
  rerun.

## P15.12a Search page

- PLAN: P15.12 split into a (search), b (favourites), c (user settings),
  d (multi-select marks), e (sleep timer), f (spoiler protection).
- jf-web: `search_page` (`GET /web/search?q=`), jellyfin-web's search on
  the server: artists, people, other videos and the searched item types
  asked at once, grouped by type and ordered as its
  `SEARCH_SECTIONS_SORT_ORDER`, episodes and videos as wide cards, its
  "no results" message. A plain GET form; `navigation.js` sends it 300 ms
  after typing (replacing the history entry) and refocuses the
  autofocused field after a swap; `/` and `s` open the page or focus its
  field (not in the theatre view or a field), the keyboard's search key
  too; a search button in the top bar (new icon); the shortcut list
  gained the search keys. No WASM.
- Tests: `search_groups_results` (field, results, empty message, the
  top bar's link); a unit test of the grouping; `.agent-tmp/web/search.mjs`
  (`/`, typing "nig" then "blue", the field kept focused, no history
  growth, the top bar button).

## P15.12b Favourites page

- jf-web: `favorites_page` (`GET /web/favorites`), jellyfin-web's
  Favorites tab on the server: its sixteen sections (movies to photos),
  one query each with its options (`Filters=IsFavorite`, sorted by
  series and name, 20 items), artists and people from their own routes,
  asked at once, empty sections left out, its "No favorites" message. A
  drawer entry (`Section::Favorites`). `card_section` (the titled row of
  posters or wide cards) is shared with the search page; the user menu
  is a component of its own. No WASM.
- Tests: `favorites_list_the_marked_items` (empty message, drawer entry,
  a favourite in its section); a unit test of the queries;
  `.agent-tmp/web/favorites.mjs` (mark on the item page, see it through
  the drawer, unmark); search, keys, home-sections, card-menu and
  wasm-loads rerun.

## P15.12c1 Playback and subtitle settings
- P15.12c split into c1 (server-stored playback and subtitle settings)
  and c2 (per-browser settings and display) in PLAN.md.
- `/web/settings/playback` and `/web/settings/subtitles`, plain forms
  rendered on the server, with tabs (`settings_nav`) shared with the home
  screen page and a "Settings" entry in the user menu. Each setting is
  where jellyfin-web keeps it: audio and subtitle languages, default
  audio track, remembered choices, next episode and subtitle mode in the
  user configuration (`POST /Users/Configuration`); "Up next" and the
  skip lengths in the `usersettings` display preferences (client emby),
  lengths only from jellyfin-web's choices. `settings_store` loads and
  saves both.
- The player gets `PlayerPreferences` with its target: the arrow keys and
  OSD buttons skip by the chosen lengths, the "Up next" card and the
  automatic next episode follow the settings.
- The server answers `enableNextVideoInfoOverlay` as "False" even when
  unset, so our choice is also kept under `rsenablenextvideoinfooverlay`
  (ADR 0037 notes; pitfalls).
- Tests: `user_settings_store_where_jellyfin_web_does`; unit tests of the
  store and the form; `.agent-tmp/web/settings.mjs` (change, reload,
  kept; → skips 15 s and ← 5 s after the change; settings restored);
  search, favorites, keys, home-sections and wasm-loads rerun.

## P15.12c2 Settings kept in the browser; display language
- `browser_settings` reads what jellyfin-web keeps in local storage
  (`appSettings`): `subtitleburnin` (all four choices: `all` drops WebVTT
  from the device profile, `allcomplexformats` ASS/SSA),
  `alwaysBurnInSubtitleWhenTranscoding` (sent in `PlaybackInfo`), and the
  streaming limits per media and network; the video and music players
  send the chosen limit (`GET /System/Endpoint` decides home network or
  internet, asked only when a fixed limit is chosen; "Auto" keeps the
  profile's 120 Mbit/s, no bitrate test).
- `local_fields` renders the fields with their defaults below the server
  forms (playback: video quality at home and over the internet, music
  quality; subtitles: burn-in, always burn in, our text size), and the
  new display page (`/web/settings/display`, first tab, where the user
  menu's Settings now leads) with jellyfin-web's display languages
  (`LANGUAGE_CHOICES`, generated by `scripts/gen-web-strings.py` from
  its display settings template).
- `LocalSettings`, a lazy island with no view (4.9 KB), shows the stored
  values and stores each change at once; the language also sets the
  `jf_language` cookie and reloads the page.
- web-sys features `HtmlInputElement`, `HtmlSelectElement`, `NodeList`.
- Tests: the fields and keys in `user_settings_store_where_jellyfin_web_does`;
  unit tests of the keys, limits, choices and burn-in;
  `.agent-tmp/web/local-settings.mjs` (change, reload, kept under
  jellyfin-web's keys; `PlaybackInfo` with the 4 Mbit/s home limit,
  `AlwaysBurnIn...` and no subtitle profiles, ASS and SubRip burned in;
  German after choosing it, back with "Auto"); settings, search,
  favorites, keys, home-sections and wasm-loads rerun.

## P15.12d Selecting cards to mark them
- Library grids (`data-multi-select`) get a "Select" button and a
  selection bar (`SelectionBar`: count, Select All, Mark played, Mark
  unplayed, close), hidden until a selection starts. Poster cards carry
  their item id (`data-id`, as jellyfin-web's).
- `MultiSelect`, a lazy island with no view (9 KB): a long press on a card
  (550 ms, moving less than 5 px, mouse or touch, as jellyfin-web's
  `multiSelect`) or the button starts the selection; clicks (and Enter)
  then select instead of opening; Escape or the close button ends it.
  The click that ends a long press and the touch's link menu are
  swallowed. Only the two marks (jellyfin-web's menu also offers
  collections, playlists, delete, grouping and refresh, which belong to
  later phases).
- The marks are the bar's form, posted in place to `/web/items/played`
  (`user_data_change::set_played_many`): the selected ids (at most 1000,
  checked), one API call each (8 at a time) as jellyfin-web makes them,
  then back to the page (`next`), which comes back with the new marks.
- `PostedForm` moved to its own module (repeated names kept).
- web-sys feature `HtmlFormElement`.
- Tests: `selected_cards_are_marked` (markup, marks both ways, refused
  forms); a unit test of `PostedForm`; `.agent-tmp/web/select.mjs` (long
  press, clicks, Mark played, keyboard, Escape, Select All, Mark
  unplayed, a plain click still opens; played states restored) and a
  long touch and tap on a phone-sized view; wasm-loads, keys, search,
  favorites and home-sections rerun.

## P15.12e Sleep timer by episodes
- jellyfin-web 10.11.11 has no sleep timer (its sources mention sleep
  only for scheduled task triggers), so it is ours: ADR 0038.
- `SleepTimer` (jf-web `sleep_timer`): the episodes still to play, the
  current one included, kept per tab in session storage
  (`rssleeptimer`). The OSD has a sleep menu (new `sleep` icon; shown for
  episodes with a next one, highlighted while a timer runs): Off, "Stop
  after this episode", "Stop after {n} episodes" (2 to 5).
- `Player::ended` asks the timer before playing the next episode; the
  last allowed episode ends without one and clears the timer, and shows
  no "Up next" card. "Start now" and the next-episode key play the next
  and use one episode (`Player::play_next` versus the automatic
  `open_next`).
- Strings `RsSleepTimer`, `RsSleepAfterThisEpisode`, `RsSleepAfterEpisodes`.
- Tests: unit tests of the count; `.agent-tmp/web/sleep.mjs` (set "after
  2 episodes", kept over a reload, the first ends and the next plays,
  the second ends and playback stops there with the timer off; played
  states restored); keys, settings, select and wasm-loads rerun.

## P15.12f Spoiler protection
- jellyfin-web has none (its only "spoilers" is a SyncPlay comment), so
  it is ours: ADR 0039.
- One setting per user, `rsspoilerprotection` in the `usersettings`
  display preferences, set by a plain form on the Display settings page
  (`POST /web/settings/display`). `ShellData` loads it with the user and
  views; `Page` carries it and `page_shell` provides it to components
  (`SpoilerProtection::current`).
- An episode neither played nor started is protected: its own pictures
  are asked with the image API's `blur` (`CardImage::is_of`, `blurred`),
  in poster and wide cards, the episode list, the episode's hero and the
  player's "Up next" card (series or season art stays sharp); its
  description folds behind "Show description" (`<details>`) in the
  episode list and on its page.
- `playback_target` now loads the next episode's DTO and builds the card
  after the settings; `Hydration::needed_by`.
- Tests: `spoiler_protection_folds_unwatched_descriptions` (off by
  default, on, a played episode left open, the episode page, off again);
  unit tests of the rule and the blurred address;
  `.agent-tmp/web/spoilers.mjs` (blurred still and folded text on the
  unstarted episode only, opening one, the episode page, Up next using
  series art, off again); keys, settings, select, sleep (its restore now
  waits for the last report) and wasm-loads rerun.

## P15.13a Dashboard shell and home; About
- P15.13 split into a-j in PLAN.md (jellyfin-web's dashboard and wizard
  pages; Live TV, plugins, branding and trickplay left out).
- `/web/dashboard` (`dashboard_page`), administrators only (`ShellData::
  is_administrator`; others get 403, also for its forms); an
  "Administration" heading and Dashboard entry in the drawer (new
  `Drawer` component, `dashboard` icon); `DashboardFrame` lists the
  dashboard's sections beside its pages.
- The home, as jellyfin-web's widgets: server name and versions, Scan All
  Libraries (starts the `RefreshLibrary` task; disabled while it runs),
  Restart and Shutdown behind a confirming popover; running tasks with
  progress; devices active in the last 960 s; the last day's activity
  (7) and last week's alerts (4); the server's folders with free space.
  Not yet: item counts (`GET /Items/Counts` is not served).
- `GET /rs/System/About` (jf-api `about_routes`, anonymous): version,
  Jellyfin release, licence, the JPEG XL backend (`jf_images::
  jxl_backend`) and, for an AGPL backend, the source address set at build
  time (`JF_SOURCE_URL`). The About page (`/web/about`, user menu) and the
  dashboard's About card show it.
- Tests: `dashboard_is_for_administrators` (refused, no drawer entry, the
  About page; then as administrator the cards and a scan); unit tests of
  the sizes and the About answer; `.agent-tmp/web/dashboard.mjs`
  (drawer, cards, the restart confirmation cancelled, a scan, the About
  page); keys, settings, select and wasm-loads rerun.

## P15.13b General and networking settings
- `config_form`: a settings form over a configuration object kept as
  JSON (fields it does not show go back unchanged): text, number (a bad
  one keeps the stored value), flag, comma-separated list, password
  (changed only when typed) and choice (stored as a boolean when the
  stored value is one) fields, in titled sections with jellyfin-web's
  labels and help.
- `server_settings_page`: General (`/web/dashboard/settings`,
  `/System/Configuration`: server name, display language from
  `/Localization/Options`, cache and metadata folders, Quick Connect,
  scan and image concurrency) and Networking (`/web/dashboard/networking`,
  the `network` named configuration: jellyfin-web's fields), each with
  its entry in the dashboard's list. The metadata language and country
  go with the libraries (P15.13e), where jellyfin-web has them.
- Tests: `dashboard_settings_pages_save_the_configuration`; unit tests of
  the form's reading and showing; `.agent-tmp/web/server-settings.mjs`
  (change, save, reload, kept; both configurations restored).
- Fixed in passing: the dashboard's "now playing" line used the music
  player's `.now-playing` class (a full-screen layer); it is
  `.session-playing` now.

## P15.13c Users: list, add, delete
- `/web/dashboard/users` (`users_page`): every user with administrator
  and disabled marks and their last activity; Delete asks in a popover
  and posts `/web/dashboard/users/{id}/delete` (`DELETE /Users/{id}`).
- `/web/dashboard/users/add`: name, password and library access; creates
  the user (`POST /Users/New`) and then sets their access
  (`POST /Users/{id}/Policy`), as jellyfin-web does. The libraries come
  from `/Library/VirtualFolders` (their item ids are a policy's folder
  ids; jellyfin-web asks `/Library/MediaFolders`, which we do not serve).
- `LibraryAccess` (`library_access`): the fieldset, also for P15.13d.
- Tests: `dashboard_adds_and_deletes_users` (a shared `api_json` helper
  reads the API as the browser's user); a unit test of the access form;
  `.agent-tmp/web/users.mjs` (add with one library, the new user sees
  only it, delete); keys, settings, select and wasm-loads rerun.

## P15.13d One user's pages
- `user_edit_page`: `/web/dashboard/users/{id}/{profile|access|parental|password}`
  with tabs, as jellyfin-web's: Profile (name, then the policy's
  switches: remote access, administrator, collection and subtitle
  management, playback and transcoding, the remote bit rate limit in
  Mbit/s, remote control, downloads, disabled, hidden, login attempts,
  sessions; Live TV, deletion, SyncPlay and login providers left out),
  Access (libraries and devices), Parental Control (highest rating from
  `/Localization/ParentalRatings`, grouped by score; blocked unrated
  kinds; allowed and blocked tags; access schedules left out) and
  Password (the current one when editing oneself; a mismatch is told;
  Reset Password). Each save says so (`?saved=`). Users' names in the
  list link to their profile; adding a user leads there.
- `config_form` gains bit rates in Mbit/s, ticked lists and choices
  stored as numbers or none, and `fields_view` for forms of a page's
  own; `access_list` (replacing `library_access`) edits "all, or these"
  pairs of the policy as JSON.
- Components are called when `view!` is evaluated, so a page builds the
  ones that need context inside its `page_shell::render` body
  (pitfalls).
- Tests: `dashboard_edits_a_user`; unit tests of the new field kinds and
  the access lists; `.agent-tmp/web/user-edit.mjs` (each tab saved and
  shown again, the password used to sign in; the user deleted); keys,
  settings, select, wasm-loads and users rerun.

## P15.13e Libraries
- `libraries_page`: `/web/dashboard/libraries` (each library with its
  content type and folders; Scan as jellyfin-web's recursive item
  refresh, Rename and Remove in popovers; Scan All Libraries; Add Media
  Library) and `/web/dashboard/libraries/add` (content type, name, a
  folder; `POST /Library/VirtualFolders?refreshLibrary=true`).
- `folder_browser`: the server's folders without script: a GET form
  keeps what was typed while folder links (`/Environment/
  DirectoryContents`, `/Environment/Drives` at the top) move through the
  tree; the form's last button posts (`formmethod`).
- `library_manage_page` (`/web/dashboard/libraries/manage?name=`): add and
  remove folders, and the options our scans honour (real time
  monitoring, metadata language and country; shows: specials' season
  name, series grouping; music: ARTISTS tag, custom delimiters and
  their whitelist), sent with `/Library/VirtualFolders/LibraryOptions`.
- `/web/dashboard/libraries/metadata`: the server's default metadata
  language and country (`server_settings_page`, `metadata_choices` from
  `/Localization/Cultures` and `/Localization/Countries`).
- `navigation.js` now honours a submit button's `formmethod` and
  `formaction` (it used the form's, so the add page's post was sent as a
  GET).
- Tests: `dashboard_manages_libraries`; unit tests of folder parents and
  content type labels; `.agent-tmp/web/libraries.mjs` (browse to a
  folder keeping the typed fields, add, add and remove a folder, save an
  option, rename, remove, the metadata page); dashboard, server-settings,
  users, user-edit, keys, settings, select, wasm-loads and search rerun.

## P15.13f Startup wizard
- `wizard_page`: `/web/wizard/{start|user|library|settings|remote|finish}`
  as jellyfin-web's wizard: welcome (server name, display language;
  `/Startup/Configuration`), the first user (name, password twice; a
  mismatch stays on the step; `/Startup/User`), libraries (those made so
  far and the dashboard's add form and folder browser, shared through
  `libraries_page::add_library_form` and `create_library`), metadata
  language and country, remote access (`/Startup/RemoteAccess`), finish
  (`/Startup/Complete`, then the sign-in page). Plain forms on the
  sign-in page's card, with Previous links.
- The sign-in page sends the browser to the wizard while
  `/System/Info/Public` says the server is not set up; the wizard sends
  it home once it is. Its calls are made without a token, which the API
  allows until the wizard is finished.
- Tests: `startup_wizard_sets_the_server_up`; a unit test of the steps;
  `.agent-tmp/web/wizard.mjs` (the demo server put back to "not set up",
  every step through the pages, a library added by browsing, sign in
  after finishing; configuration and library restored); keys, settings,
  select, wasm-loads and libraries rerun.

## P15.13g Playback settings
- `/web/dashboard/playback/{transcoding|resume|streaming}`, as
  jellyfin-web's pages, through `server_settings_page` and `config_form`:
  Transcoding over the `encoding` named configuration with the keys our
  ffmpeg jobs read (threads, preset, CRFs, deinterlacing, muxing queue,
  fallback font; audio VBR, downmix boost and algorithm; software tone
  mapping; throttling and segment deletion; hardware acceleration left
  for Phase 16), Resume (the five thresholds) and Streaming (the remote
  bit rate limit in Mbit/s) over `/System/Configuration`.
- `config_form` gains decimal fields; the networking fields moved to
  `network_settings`, the playback ones live in `playback_settings`.
- Tests: `dashboard_playback_settings`; `.agent-tmp/web/playback-settings.mjs`
  (each page changed, saved, reloaded, kept; configurations restored);
  keys, settings, select, wasm-loads and server-settings rerun.

## P15.13h Scheduled tasks and the activity log
- `tasks_page`: `/web/dashboard/tasks` (visible tasks by category, each
  with its last run as jellyfin-web words it: when, how long, and
  Failed, Cancelled or Aborted; a running task's progress; Start or
  Stop) and `/web/dashboard/tasks/{id}` (its description and triggers in
  jellyfin-web's words, each removable; a form adding a daily, weekly,
  interval or startup trigger with a time limit; the whole list sent to
  `/ScheduledTasks/{id}/Triggers`).
- `activity_page`: `/web/dashboard/activity` (all, users' or system
  entries, a hundred to a page, with time, level, name, overview, type).
- Tests: `dashboard_tasks_and_activity`; unit tests of durations, times,
  posted triggers and the log's views; `.agent-tmp/web/tasks.mjs`
  (categories, a trigger added and removed, a task started, the log's
  views and pager); keys, settings, select and wasm-loads rerun.

## P15.13i Logs, devices and API keys
- `logs_page`: `/web/dashboard/logs` (jellyfin-web's slow response
  warning settings; the log files, newest first, with date and size)
  and `/web/dashboard/logs/{name}` (the file's text; `ApiClient::get_text`).
- `devices_page`: `/web/dashboard/devices` (each device's name, app, last
  user and activity; Edit renames it through `/Devices/Options`, Delete
  signs it out, both in popovers; Delete All signs out every device but
  this one).
- `api_keys_page`: `/web/dashboard/keys` (each key with its app and date
  issued, Revoke asked first; a form creating one for a named app).
- `dashboard_page::render_page`: the shared frame of these pages.
- Tests: `dashboard_logs_devices_and_keys`; `.agent-tmp/web/system.mjs`
  (a log opened, a device renamed and named back, a key created and
  revoked); keys, settings, select, wasm-loads and dashboard rerun.


## P15.13j Backups
- `backups_page`: `/web/dashboard/backups` (jellyfin-web's form: the
  database always, metadata and subtitles when ticked, trickplay not
  made; every backup newest first with its date, server version,
  contents and path) and `/web/dashboard/backups/restore` (Restore asked
  first in a popover; posts the manifest's path as `ArchiveFileName`,
  whose file name the API takes, then shows the restore notice).
- Dashboard section "Backups"; strings from jellyfin-web added.
- Tests: `dashboard_backups` (created with metadata, listed with the
  confirming Restore, an unknown archive answers 404);
  `.agent-tmp/web/backups.mjs` (one created and listed, the confirmation
  opened and closed, the file removed); keys, settings, select and
  wasm-loads rerun. P15.13 is done.

## P17.1a jf-audio: codec traits and signal comparison
- New L1 crate `jf-audio` (ADR 0040: native codecs live there, demuxing
  stays in jf-probe; the decoder and encoder floors of the harness).
- `AudioCodec` (ffprobe's codec names, PCM encodings, `is_lossless`),
  `AudioSpec`, `PcmBuffer` (interleaved f32; integers on ffmpeg's
  `flt` scale so lossless decoders compare bit-exactly with
  `ffmpeg -f f32le`), `DecoderConfig`/`AudioDecoder`,
  `EncoderConfig`/`EncodedFrame`/`AudioEncoder`, `AudioError`.
- `signal_compare::compare`: the lag with the least mean squared
  difference of the channel sums over 8192 frames from the first audible
  one, SNR per channel over the shared frames, bit-exactness, length
  difference.
- Layer table (xtask, PLAN 2 and 3.1) gains jf-audio at L1.
- Tests: unit tests on synthetic tones (delays either way, noise per
  channel, shapes).

## P17.1b Decoder harness
- jf-media `conformance_case`: `ConformanceCase::in_folder` lists every
  audio stream of the clips jf-probe demuxes natively (Matroska, MP4);
  `run` decodes one through a decoder opener, gets jellyfin-ffmpeg's
  decode (`-c:a pcm_f32le -f wav -` to a pipe) and compares with a lag
  of up to two frames, giving `CaseOutcome` (passed, failed with the
  reason, unsupported, error). Synchronous: offline tooling.
- jf-audio: `DecoderFloor` (lossless bit-exact; lossy 60 dB, AC-3 and
  E-AC-3 40 dB for their decoder-side dither) and `max_frame_length`;
  `read_float_wav` (ffmpeg's piped WAV: sizes unknown, chunks before
  `data` skipped); `open_decoder`, the registry; `PcmDecoder` (every PCM
  encoding on ffmpeg's float scale, 24-bit through s32 as ffmpeg does).
- Tests: unit tests (PCM scale, WAV reading, floors); jf-media
  `conformance_cases` (the PCM clips bit-exact, a noisy and a shortened
  decoder fail, AAC unsupported).

## P17.1c1 Encoder harness
- PLAN splits P17.1c into c1 (encoder harness) and c2 (status file,
  enabled list).
- jf-media `encoder_case`: `EncoderCase::run` encodes `test_signal`
  (tones per channel, a sweep, quiet noise, on the 16-bit grid),
  writes the packets with `ElementaryFile` (WAV for little-endian PCM,
  ADTS, a native FLAC stream, AC-3/E-AC-3/MP3/MP2/DTS/TrueHD/MLP back to
  back; Ogg and MP4 later), decodes it with jellyfin-ffmpeg and judges
  `RoundTrip::Lossless` (bit-exact) or `RoundTrip::Lossy` (against
  jellyfin-ffmpeg's encoder for the codec, in Matroska, at the same bit
  rate). `conformance_case::ffmpeg_decode` is shared.
- jf-audio: `PcmEncoder` (ffmpeg's rounding and clipping; 24-bit as the
  top bytes of s32), `open_encoder`, `EncoderFloor` with
  `lossless_shortfall`/`lossy_shortfall` (1 dB margin, 10 % bit rate),
  `test_signal`, `write_wav`/`write_float_wav` (module renamed
  `wav_file`).
- Tests: unit tests (PCM round trips, rounding and clipping, floors,
  ADTS and FLAC files, the signal); jf-media `encoder_cases` (PCM
  s16/s24 5.1/f32 bit-exact, jellyfin-ffmpeg's AC-3 encoder wrapped as
  ours passes and fails at half the bit rate, 8-bit PCM fails, Opus
  unsupported).

## P17.1c2 Codec status file and enabled codecs
- `cargo xtask codec-status [--check]` runs jf-media's
  `codec_status::codec_status_document_is_current` (as `api-coverage`
  runs jf-api's test), which writes or checks `docs/codec-status.md`:
  the reference ffmpeg's version, a summary per codec family (enabled,
  passes, fails, none, untested), every decoder case and the encoder
  cases (PCM, and FLAC, Opus and AAC configurations still without
  encoders). Skipped without jellyfin-ffmpeg.
- jf-audio `enabled`: `CodecDirection`, `FAMILIES`, `is_enabled`,
  `is_family_enabled` (PCM decode and encode); `AudioCodec::family`. A
  test reads the status file's summary and fails when an enabled family
  is not "enabled" there or the other way round.
- AGENTS.md notes the generated file. P17.1 is done.

## P17.2a Codec clips and the symphonia wrapper (MP3, MP2)
- PLAN splits P17.2 into a-d.
- `scripts/gen-codec-vectors.sh` makes `testdata/codecs/` (1.2 MB):
  Matroska clips from jellyfin-ffmpeg's encoders (MP3 CBR, VBR joint
  stereo and mono 22 kHz, MP2, FLAC 16/24-bit, ALAC, Vorbis, AAC-LC,
  Opus, AC-3, E-AC-3, DTS) of a signal with tones, a chirp and noise.
  The status file scans it before `testdata/media`.
- jf-audio `SymphoniaDecoder` over symphonia 0.6.1 (MPL-2.0; features
  mp2, mp3, flac, alac, vorbis, aac, opt-simd): packets through
  `decode_ref`, no gapless trimming, interleaved f32 out. MP3 and MP2
  decoders enabled: MP3 119-123 dB, MP2 81-85 dB against
  jellyfin-ffmpeg.

## P17.2b FLAC, ALAC and Vorbis through symphonia
- `SymphoniaDecoder` gains FLAC, ALAC and Vorbis: setup bytes cut to
  what symphonia reads (FLAC's bare STREAMINFO from Matroska's `fLaC`
  blocks or MP4's `dfLa`; ALAC's cookie from MP4's inner `alac` box),
  Vorbis channels reordered to ffmpeg's order.
- FLAC (stereo 16-bit, 5.1 24-bit, 7.1) and ALAC (stereo 16- and 24-bit,
  Matroska, MP4, MOV) decode bit-exact: enabled. Vorbis stereo reaches
  138 dB but 5.1 fails (symphonia's decode is wrong there): not enabled.
- `jf_audio::max_lag`: lossless codecs search 64 frames (a shift fails
  them anyway); jf-audio builds with opt-level 3 in the dev profile, so
  the status test takes about a second instead of minutes.

## P17.2c AAC through symphonia
- `SymphoniaDecoder` takes AAC; `is_plain_aac` declines anything but
  AAC-LC mono or stereo (symphonia fails 5.1 and has no SBR/PS), so
  those streams stay on ffmpeg. `SymphoniaDecoder::handles` routes every
  codec it has an id for. jf-media's `ConformanceCase` gives AAC from MP4
  its AudioSpecificConfig (`remux_track::entry_config`, now crate-wide).
- AAC-LC passes at 125-139 dB against jellyfin-ffmpeg: decoder enabled.
- Tests: the wrapper's ALAC cookie, AAC config and Vorbis order unit
  tests (meant for P17.2b; they had not been added).

## P17.2d Opus decoder
- `jf_audio::NativeOpusDecoder` over `opus-pure` 0.2.6 (BSD-3-Clause,
  pure Rust port of libopus 1.6.1): `OpusHead` (Matroska) or `dOps`
  (MP4) read for channels, gain and mapping; standard layouts of
  families 0 and 1 only; 48 kHz out, gain applied, family 1 reordered to
  ffmpeg's order (`channel_order`, shared with the Vorbis wrapper).
  `opus-decoder`, the planned crate, panicked in debug builds and gave
  the same results, so it was dropped.
- The harness compares Opus with jellyfin-ffmpeg's libopus decoder
  (`jf_audio::reference_decoder`, ADR 0040 notes): ffmpeg's own decoder
  is about 20 dB off libopus on mono, SILK and 5.1 streams. Every Opus
  clip passes at 80-88 dB: decoder enabled. P17.2 is done.
- opus-pure builds with opt-level 3 in the dev profile.

## P17.3a AC-3 and E-AC-3 decoders
- PLAN splits P17.3 into a (AC-3, E-AC-3) and b (DTS).
- jf-audio `OxideavDecoder` over `oxideav-ac3` 0.0.12 and
  `oxideav-core` 0.1.43 (MIT): F32 output without downmix, WAVE channel
  order, full DRC as ffmpeg decodes.
- The AC-3/E-AC-3 floor is 30 dB: two correct decoders differ by the
  random dither each puts in zero-bit mantissas; measured flat across the
  spectrum while the undithered LFE matches at 108 dB (ADR 0040 notes).
  Every clip passes (33-84 dB): both decoders enabled.

## P17.3b DTS core decoder
- `OxideavDecoder` gains DTS through `oxideav-dts` 0.0.3 (MIT): planar
  32-bit samples scaled by 2^-31, channels moved from the core's order
  to ffmpeg's by the frame header's AMODE (`channel_order::dts_offsets`).
- The DTS clips pass at 97-121 dB against jellyfin-ffmpeg: enabled.
  DTS-HD extensions are not decoded (the core is); no DTS-HD clip exists
  to check. P17.3 is done.

## P17.4a FLAC encoder
- PLAN splits P17.4 into a (FLAC) and b (Opus).
- jf-audio `FlacEncoder` over `flacenc` 0.5.1 (Apache-2.0, default
  features off): samples quantised as ffmpeg converts float, fixed
  4096-frame blocks encoded one at a time, STREAMINFO (the extradata)
  updated after each frame, MD5 left zero. `EncoderConfig` gains
  `bits_per_sample` (FLAC 16 or 24).
- The stereo and 5.1 harness cases come back bit-exact through
  jellyfin-ffmpeg: FLAC encoding enabled. A unit test round-trips 24-bit
  through the native FLAC decoder.

## P17.4b Opus encoder
- jf-audio `NativeOpusEncoder` over `opus-pure`: 20 ms packets,
  complexity 10 and unconstrained VBR as ffmpeg's libopus encoder, the
  last packet padded with silence, packet times starting at minus the
  pre-skip; the OpusHead (extradata) serialised here. Mono and stereo
  only: opus-pure's surround encoder (even bit split, no LFE mode) was
  4 dB below libopus at 25 % more bits on 5.1.
- `write_ogg_opus` (opus-pure's `OggOpusWriter`); jf-media
  `ElementaryFile` writes Opus as Ogg.
- Stereo passes (24.7 dB, libopus 24.6 dB, 138 kbit/s for 128): Opus
  encoding enabled. P17.4 is done.

## P17.5 AAC-LC encoder (not enabled)
- jf-audio `NativeAacEncoder` over `oxideav-aac` 0.1.7 (MIT): `s16`
  input in ffmpeg's order, ADTS frames cut to raw AAC with an
  AudioSpecificConfig extradata, 1024 frames of priming and a flush
  frame. Rates of ASC indexes 0-11, 1-6 or 8 channels.
- The harness keeps it off: 22.1 dB against jellyfin-ffmpeg's 24.2 in
  stereo, 23.2 against 25.3 in 5.1; 10 % more bit rate still trails by
  1.4 dB (docs/pitfalls.md). AAC encoding stays on ffmpeg.
- The test signal's LFE channel now holds only 50 and 80 Hz tones, so
  lossy 5.1 round trips measure something (they read 0 dB before).
- oxideav-aac builds with opt-level 3 in the dev profile.

## Hand-over to the laptop (2026-12-09)
- The cloud session stopped after P17.5 at the user's request: Phase 16
  moves to the user's Arch Linux laptop. P17.6 was evaluated, not
  built: `rassa` (Rust libass port) against jellyfin-ffmpeg's burn-in,
  notes under P17.6 in PLAN.md.

## Laptop setup (2026-12-09)
- The user's laptop (CachyOS/Arch, AMD Radeon 780M APU, RADV from Mesa
  26.3.1, PostgreSQL 19.0 in Podman) checked against
  docs/dev-environment.md and given its own section there, with the
  VK_KHR_video_* extensions RADV offers (H.264, HEVC, AV1 and VP9
  decode; H.264, HEVC and AV1 encode).
- The first full check run there found four machine-dependent results,
  fixed: by-name names sorted with `COLLATE "C"` (the Podman image's
  `en_US.utf8` put `crime` before `Crime`); the segment-parallel test
  derives `-threads` from the core count; the PGS burn-in test judges
  frames up to 1.5 s only (ffmpeg's decoder threads, at least 14 cores,
  keep the last picture to the end of a 2 s clip); docs/codec-status.md
  regenerated (Opus stereo 24.8 dB here, 24.7 in the cloud). Notes in
  docs/pitfalls.md.

## P16.1 GPU device setup (jf-gpu)
- New L1 crate `jf-gpu` over `vulkanalia` 0.35 (Apache-2.0) instead of
  the plan's `ash`, whose last release lacks AV1 encode, VP9 decode and
  video_maintenance2 (user decision; ADR 0041). The Vulkan loader is
  opened at run time; `unsafe` only in `jf_gpu::vulkan`.
- `jf_gpu::probe` picks the device offering the most codec operations
  (discrete on a tie) with Vulkan 1.3 and a decode queue, and asks
  `vkGetPhysicalDeviceVideoCapabilitiesKHR` for each of nine profiles
  (H.264 Baseline/Main/High, HEVC Main/Main 10, AV1 Main 8/10-bit, VP9
  profiles 0 and 2) per direction: extents, DPB slots, references and
  the highest level. `VideoDevice::open` also creates a logical device
  with one decode and one encode queue, the codec extensions and
  synchronization2.
- jf-media `GpuBackend` (`BackendKind::Gpu`) sits between the native
  remuxer and ffmpeg; it declines every job, naming the device found or
  why none was, until P16.5. jf-server probes at startup
  (`AppState::probe_gpu`, logged) and has a default `vulkan` feature.
- On the development GPU (RADV, an RDNA3 APU) every profile decodes,
  and all but VP9 encode. The validation layer caught dangling extension-name pointers
  in the first draft (docs/pitfalls.md, "GPU pipeline").

## P16.2 libplacebo bindings (jf-placebo-sys)
- New L1 FFI crate `jf-placebo-sys` (ADR 0042): `build.rs` finds the
  system libplacebo with pkg-config (7.349 or newer) and runs bindgen
  over `wrapper.h` (log, gpu, vulkan, renderer, colorspace, tone
  mapping, upload), because libplacebo's structures change with its API
  version. C enums are newtypes; `pl_log_create` is re-exported from its
  versioned symbol.
- Owning wrappers: `PlaceboLog` (messages to `tracing`, target
  `libplacebo`), `PlaceboVulkan` (`pl_vulkan_create`, a device of
  libplacebo's own until P16.4 imports jf-gpu's) and `Renderer`, with
  borrows tying their lifetimes together. Tests make all three on the
  GPU, clean under the validation layer.
- Installed in the workspace: `bindgen` 0.73.2 (runtime libclang) and
  `pkg-config` 0.3.34 as build dependencies.
- jf-server's integration tests run with 8 test threads on the 16-thread
  laptop: on 16 they sometimes timed out waiting for sqlx's shared test
  connections (docs/dev-environment.md).

## P16.3a H.264 stream state (jf-gpu, CPU only)
- PLAN splits P16.3 into a (stream state) and b (Vulkan decode).
- `jf_gpu::h264::H264Stream` (ADR 0043): parameter sets and slice headers
  through cros-codecs' parser, our own picture order counts (types 0-2),
  reference marking (sliding window and MMCOs over cros-codecs' `Dpb`),
  bumping and output (C.4). It emits `StreamEvent::Decode` (an
  `H264Picture`: slices with start codes and their offsets, order
  counts, frame_num, IDR id, references with their DPB slots) and
  `StreamEvent::Output`. Declines interlaced coding, data partitioning,
  frame_num gaps, non-4:2:0 chroma and high bit depths
  (`jf_gpu::DecodeError`).
- Fixtures: `scripts/gen-video-fixtures.sh` makes seven tiny Annex B
  clips with jellyfin-ffmpeg (Baseline, B-pyramid with four references,
  four slices, CAVLC with weighted prediction, cropped, open GOP,
  interlaced) with their decode-order pts and framemd5 in
  `testdata/video/`. Tests check the output order against the pts and
  that no slot is overwritten before output.
- Installed in the workspace: `cros-codecs` 0.0.6 (default features off).
- jf-web's unit tests had `serde_json` only through the `ssr` feature
  that jf-server switches on; now a dev-dependency, so they build when
  jf-server's tests run separately.

## P16.3b Vulkan H.264 decode (jf-gpu)
- `jf_gpu::H264Decoder` (ADR 0044) decodes `H264Stream`'s pictures:
  video session with bound memory, a parameters object rebuilt when an
  SPS or PPS changes (`StdSps`/`StdPps` from cros-codecs' sets), one
  NV12 DPB image per slot and, when DPB and output are distinct, one
  output image per slot, a growing bitstream buffer, and
  `vkCmdDecodeVideoKHR` with the std picture and reference infos
  (`H264DecodeInfo`). `read_output` copies a frame to the host
  (`Nv12Frame`, `to_planar` for the visible rectangle) on the general
  queue.
- `VideoDevice` now opens a general queue (graphics, compute, transfer)
  and finds memory types; small owning wrappers `GpuBuffer`,
  `GpuImage`, `OneTimeCommands`, `VideoSession`.
- vulkanalia's array-returning wrappers for video formats and session
  memory requirements pass uninitialised structures; replaced with raw
  calls (docs/pitfalls.md).
- Tests: the six progressive fixtures and a new one with custom scaling
  lists decode bit for bit like jellyfin-ffmpeg's framemd5, clean under
  the validation layer. `H264Stream` also declines slice groups (FMO).
- Installed in the workspace: `md-5` as a jf-gpu dev-dependency.

## P16.4 libplacebo stage (jf-gpu)
- `jf_gpu::PlaceboStage` (ADR 0045) imports jf-gpu's `VideoDevice` into
  libplacebo (`pl_vulkan_import` on the general queue) and renders the
  picture in a decoder slot, scaled and colour converted, into a
  `ScaledFrame` (NV12, any even size, read back as `Nv12Frame`). Decoded
  images are wrapped per render; both images are released to libplacebo
  and held back on a timeline semaphore the host waits on.
- `VideoDevice` enables libplacebo's required features (timeline
  semaphores, host query reset), remembers its extensions and has one
  queue lock for every submit and idle wait, which libplacebo takes
  through its queue callbacks. Decode output images are now sampleable,
  with plane views allowed.
- `jf_gpu::VideoColour` (H.273 code points) for the colour on each side.
- jf-placebo-sys: `PlaceboGpu` (device, renderer and log owned together,
  created by libplacebo or imported) replaces `PlaceboVulkan` and
  `Renderer`.
- Tests: same size keeps luma within dithering, halving matches a box
  filter and not a shifted one, a BT.601 matrix is converted to BT.709;
  clean under the validation layer.
- Installed in the workspace: `parking_lot` (already in the lock file)
  for jf-gpu's queue lock.

## P16.5a Vulkan H.264 encode (jf-gpu)
- `jf_gpu::H264Encoder` (ADR 0046): encode session on the device's
  encode queue, SPS/PPS built from `H264EncodeSettings` (cropping, VUI
  with colour and timing, level from table A-1) and read back from the
  driver, IDR and P pictures with one reference in a two-layer DPB
  image, CBR/VBR/constant QP rate control, a feedback query for the
  bytes written. `EncodedFrame` holds Annex B data (SPS and PPS before
  every IDR picture).
- `PlaceboStage::new_encoder_frame` makes a `ScaledFrame` of the
  encoder's coded size that libplacebo renders into and the encoder
  reads; `VideoDevice` exposes its encode queue; `GpuImage` takes array
  layers; the video profile chain is shared by decode and encode
  (`VideoProfile`).
- Tests: the fixture scaled to 192x136 encodes and decodes again above
  35 dB per picture at QP 20, IDR pictures every 12; CBR and VBR at
  400 kbit/s land within half of the target over one second; level
  choice unit tests. jellyfin-ffmpeg decodes the stream cleanly.

## P16.5b1 GPU transcode segments (jf-media)
- `jf_media::gpu_transcode::GpuTranscode` (ADR 0047): opens a job's
  source like the remuxer (`job_streams::JobStreams`, factored out of
  `RemuxSource::open_job`), writes an `avc1` video track from the
  encoder's SPS/PPS (`encoded_h264::avc_config`) and makes each fMP4 or
  MPEG-TS segment by decoding from the keyframe before it
  (`segment_window::VideoCut::Decode`, `RemuxSource::read_packets`),
  rendering and encoding the pictures shown inside it from an IDR
  picture, and copying the audio as the remuxer does.
- `GpuTranscode::check` takes progressive 8-bit 4:2:0 H.264 transcoded
  to H.264 with copied or no audio, in containers and segment formats
  the remuxer packages (`RemuxSource::check_packaging`, split out of
  `RemuxSource::check`); `gpu_encode_settings::h264_settings` maps the
  job to the encode (output size, VBR at the job's bitrate, IDR at least
  every ten seconds, the source's frame rate and colours; frame rate
  changes declined). `RemuxError::Gpu` carries GPU failures.
- Features: jf-media `gpu` (default) builds the path; jf-api `gpu` and
  jf-server `vulkan` turn it on.
- Fixture `gpu_h264_aac.mp4` (320x240 with B pictures and AAC,
  `scripts/gen-probe-fixtures.sh`). Tests: 1.5 s segments transcoded to
  256x192 read back by jellyfin-ffmpeg with every source picture once,
  each segment starting at its playlist time with a keyframe, the audio
  copied, decoding cleanly and above 35 dB luma (about 40.8) against the
  source scaled; MPEG-TS segments decode alone; job checks and settings.

## P16.5b2 Serving GPU transcodes (jf-media, jf-api)
- `GpuBackend` accepts HLS jobs `GpuTranscode::check` takes when the
  startup probe's capabilities decode the source's H.264 profile at its
  coded size and encode H.264 High at the output size (progressive jobs,
  devices without an encode queue and other sizes declined with the
  reason). Milestone M6: H.264 → H.264 transcodes on the GPU end to end.
- `jf_media::shared_gpu::SharedGpu`: the `VideoDevice` opened by the
  first GPU segment and shared (an `AppState` field).
- jf-api: `HlsJobs` holds a `SegmentSource` (remux or GPU transcode,
  `OpenPlayback`, `PlaybackSlot`), the job key gains the video output,
  and `hls_segment` makes either kind on a blocking thread
  (`SegmentMaker`).
- Tests: backend choice and its declines; a server without ffmpeg serves
  the GPU clip as fMP4 and MPEG-TS HLS at 256x192 with all 96 pictures,
  decoding cleanly (`hls_segments::gpu_*`, fixture `fixture_with_gpu_only`).

## P16.6a HEVC stream state (jf-gpu)
- `jf_gpu::hevc::HevcStream` (ADR 0048): VPS/SPS/PPS and slice segment
  headers through cros-codecs' `h265` parser (dependent segments take
  the independent header), picture order counts, the reference picture
  set (`reference_picture_set`, 8.3.2; a missing used reference is an
  error), the DPB and C.5.2 output order; `StreamEvent::Decode` carries
  `HevcPicture` (order count, IRAP/IDR, references with slots, the three
  current sets as slots, slice segments with start codes). RASL pictures
  of the starting IRAP picture are skipped. Declines chroma other than
  4:2:0 and depths other than 8/10.
- `DpbSlot` and `PictureId` moved to `jf_gpu::dpb_slot` and
  `jf_gpu::picture_id` (re-exported by `h264` and `hevc`).
- Fixtures (`scripts/gen-video-fixtures.sh`, `make_hevc`): Main with a
  B-pyramid and IDR GOPs, open GOP with leading pictures, Main 10,
  three slices at a cropped 200x140, and 4:2:2 10-bit (declined), each
  with pts and framemd5 oracles.
- Tests: output order equals jellyfin-ffmpeg's for every fixture, no
  slot is overwritten before output, every reference is in its slot,
  decoding from a later CRA picture skips its leading pictures.

## P16.6b Vulkan HEVC decode (jf-gpu)
- `jf_gpu::HevcDecoder` (ADR 0049): Main to NV12, Main 10 to P010,
  parameters object from VPS/SPS/PPS std structures
  (`vulkan::std_h265_vps`, `std_h265_sps`, `std_h265_pps`,
  `std_h265_common`; explicit short-term sets, default scaling lists when
  the SPS sends none), per-picture info in `vulkan::h265_decode_info`.
- `vulkan::decode_session::DecodeSession`: session, images, bitstream,
  submission and readback shared by `H264Decoder` and `HevcDecoder`;
  `PictureFormat` (NV12, P010) for images, profiles, capability checks
  and readback.
- `DecodedFrame`, `P010Frame` (public), `to_planar` as `yuv420p10le`.
- Fixture `hevc_scaling_lists` (default lists); tests: every HEVC
  fixture bit-exact against jellyfin-ffmpeg, Main 10 as P010, a stream
  cut at a CRA picture equal to the full decode's tail. The framemd5 and
  NAL helpers moved to the tests' `common`.

## P16.6c1 the stage renders HEVC and 10-bit pictures (jf-gpu)
- `DecodedImage` (public): a decoder's output picture lent to the stage
  (`H264Decoder::output_image`, `HevcDecoder::output_image`);
  `PlaceboStage::render` takes it instead of a decoder and a slot.
- The stage wraps P010 sources (`pl_bit_encoding` 16/10/6;
  `placebo_colour::repr` takes the picture format).
- Test: Main 10 pictures rendered to 8-bit NV12 stay within one step of
  the 10-bit picture rounded (luma clipped to the limited range).

## P16.6c2 GPU transcodes from HEVC (jf-media)
- `GpuTranscode` decodes HEVC sources (8- and 10-bit 4:2:0 SDR) through
  `SourceStream` and `SourceDecoder` (H.264 or HEVC stream state and
  decoder); the encoded track is named `h264` (TS packaging read the
  source's codec). `check` declines PQ, HLG and Dolby Vision sources;
  `GpuBackend` checks HEVC Main / Main 10 decode on the device.
- `segment_window::collect` with `VideoCut::Decode` keeps the ending
  keyframe and the pictures it leads that are shown inside the segment
  (open GOPs); without it a segment ending at a CRA picture lost its
  RASL pictures.
- Fixtures `gpu_hevc_aac.mp4` (open GOP) and `gpu_hevc10_aac.mp4`
  (`scripts/gen-probe-fixtures.sh`); segment tests per clip (the HEVC
  clip cut at its CRA picture), job and backend chain tests.


## P16.7a the stage tone maps HDR (jf-gpu)
- `HevcStream` reads mastering display and content light SEI messages
  (`hevc::hdr_messages`) into `HdrMetadata`, carried on each
  `HevcPicture` (`hdr`); `StreamEvent::Decode` boxes the picture.
- `PlaceboStage::render` takes a `PictureColour` (colour and HDR
  metadata, `From<VideoColour>`); `set_tone_mapping(ToneMapAlgorithm)`
  (Jellyfin's algorithms, BT.2390 by default) and no peak detection, as
  Jellyfin's libplacebo filter arguments; `LIBRARY_API_VERSION`.
- ADR 0050: tone mapped pictures follow the linked libplacebo (7.387's
  film response differs from jellyfin-ffmpeg's bundled libplacebo by
  about 17 dB); the reference is made by an ffmpeg linked to the same
  libplacebo and is named after its API version.
- Fixture `hevc_hdr10` (bit-exact decode test) and
  `hevc_hdr10.placebo387.yuv`; tests: the metadata is read, the algorithm
  and metadata change the picture, and the stage matches ffmpeg's filter
  on the same libplacebo (luma above 37 dB, chroma above 39 dB).

## P16.7b GPU transcodes tone map HDR (jf-media, jf-api)
- `GpuTranscode::check` takes PQ and HLG HEVC (Dolby Vision still
  declined); `GpuEncode` (encode settings, source colours, tone mapping
  algorithm) from `gpu_encode_settings::gpu_encode`: HDR sources encode
  as BT.709. The stage renders each picture with its stream's HDR10
  metadata (`SourcePicture::hdr`).
- `ToneMapAlgorithm` parses Jellyfin's names (`FromStr`); jf-api's GPU
  segments pass the `Tonemapping*` options (`hls_segment::tone_mapping`).
- Fixture `gpu_hevc_hdr10_aac.mp4`; segment test against ffmpeg's
  libplacebo filter on the same libplacebo (skipped without one) and
  BT.709 tags; jellyfin-ffmpeg's `tonemapx` is too different to compare
  with.

## P16.7c Dolby Vision through its base layer (jf-gpu, jf-media)
- `GpuTranscode::check` takes Dolby Vision with a compatible base layer
  (every Dolby Vision range type but DOVI), tone mapped from that layer;
  profile 5 (range type DOVI, or any profile 5 record) is declined.
- `HevcStream::push` skips NAL units of types 48..=63 (Dolby Vision RPUs
  are 62), which cros-codecs' parser rejected; test: a stream with an
  RPU after every slice decodes bit-exact.
- Fixture `gpu_hevc_dovi_p8_aac.mp4` (the HDR10 clip with a dvvC record,
  `scripts/gen-probe-fixtures.sh`); segment and job tests.

## P16.7 follow-up: H.264 streams with reserved NAL unit types (jf-gpu)
- `H264Stream::push` skips NAL units of the reserved and unspecified
  types 17, 18 and 22..=31, which cros-codecs' parser rejected (found in
  the P16.7c review); test: a stream with a type 30 unit after each slice
  decodes bit-exact.

## P16.8a AV1 stream state (jf-gpu)
- `jf_gpu::av1::Av1Stream` (ADR 0051) over cros-codecs' AV1 parser:
  low overhead OBUs (a missing last size field is written in), frames
  with their tile offsets and the DPB slots of their reference frame
  names (`Av1Picture`, `Av1Reference`), nine DPB slots, one output per
  temporal unit (hidden frames shown by `show_existing_frame`); Main
  profile at 8 or 10 bits, other sequences declined. OBU framing is
  checked first, as the parser panics on bad framing.
- Fixtures (`scripts/gen-video-fixtures.sh`, SVT-AV1 through
  jellyfin-ffmpeg, MD5s from libdav1d without film grain): `av1_main`,
  `av1_main10`, `av1_tiles`, `av1_keyframes`, `av1_intra_only`,
  `av1_overlay`, `av1_film_grain`, `av1_restoration`.

## P16.8b Vulkan AV1 decode (jf-gpu)
- `jf_gpu::Av1Decoder` (ADR 0052): AV1 Main decode on the shared
  `DecodeSession`, NV12 or P010, one parameters object per sequence
  header (`StdAv1Sequence`, `Av1SessionParameters`), the frame header's
  std structures from cros-codecs' parse (`Av1DecodeInfo`). Film grain
  is left out (reconstruction only). Frame ids, superres and frame size
  changes are declined.
- Value forms found by testing: `LoopRestorationSize` is log2 less 5,
  CDEF secondary strengths as coded.
- Every AV1 fixture decodes bit-exact against libdav1d (without grain).

## P16.8c VP9 decode (jf-gpu)
- `jf_gpu::vp9` (ADR 0053): our own uncompressed header parser
  (`HeaderParser`, `FrameHeader`) and superframe split instead of
  cros-codecs' (it panics on bad packets and misreads segmentation
  features); `Vp9Stream`/`Vp9Picture`: one output per packet, nine DPB
  slots, `UsePrevFrameMvs` by libvpx's rule.
- `jf_gpu::Vp9Decoder`: Vulkan VP9 decode without a parameters object,
  NV12 or P010; the device enables the `videoDecodeVP9` feature.
- `vulkan::driver_quirks`: profiles a driver gets wrong are left out of
  the capabilities and declined; RADV's 10-bit VP9 (every inter frame
  wrong, ffmpeg's Vulkan decoder alike).
- Fixtures (libvpx-vp9 through jellyfin-ffmpeg, IVF): `vp9_altref`,
  `vp9_profile2`, `vp9_backward_adaptation`, `vp9_odd_size`,
  `vp9_tiles`, `vp9_error_resilient`, `vp9_segmentation`,
  `vp9_cyclic_refresh`, `vp9_resize`. Every 8-bit one decodes
  bit-exact.

## P16.8d1 GPU transcodes from AV1 and VP9 (jf-media, jf-gpu, jf-probe)
- `GpuTranscode` takes AV1 and VP9 sources (8- or 10-bit 4:2:0, MP4 or
  Matroska/WebM): `SourceStream`, `SourcePicture` and `SourceDecoder`
  gain AV1 and VP9 variants; `SampleFraming` turns container samples
  into stream input (Annex B for H.264/HEVC; AV1 key frame samples led
  by the `av1C` configuration OBUs; VP9 as stored). The backend chain
  checks AV1 Main/Main 10 and VP9 profile 0/2 decode on the device.
- `jf_gpu::av1`: metadata OBUs (`metadata_hdr_mdcv`, `metadata_hdr_cll`)
  read into `Av1Picture::hdr`, in the SEI messages' units, for tone
  mapping.
- MP4 sample entries give their `av1C` payload as the track's codec
  configuration.
- Fix: `Mp4Demuxer::seek` to the lead track's first sample rewinds every
  track to its first sample; it used to skip samples before time 0 (AAC
  priming) when the video had no B-frame shift.
- Fixtures: `gpu_av1_aac.mp4` (SVT-AV1), `gpu_av1_hdr10_aac.mp4`
  (10-bit, HDR10 metadata OBUs), `gpu_vp9_opus.webm`; GPU segment tests
  for each (fMP4, and MPEG-TS for AV1).

## P16.8d2 AV1 film grain in the libplacebo stage (jf-gpu, jf-media)
- `jf_gpu::FilmGrain` (ADR 0054): AV1 grain parameters, offsets removed,
  from cros-codecs' `film_grain_params`; `av1::StreamEvent::Output`
  carries the grain of the frame as shown (frames shown again included).
- `PlaceboStage::render` takes `Option<&FilmGrain>` and sets
  `pl_frame.film_grain` (`vulkan::placebo_film_grain`); jf-media's
  `SourceEvent::Output` passes the grain to the stage.
- Fixture `av1_heavy_grain` (noise added before SVT-AV1) with libdav1d's
  grained pictures (`.grain.yuv`); luma grain matches libdav1d's within
  rounding.

## P16.9a HEVC encode (jf-gpu)
- `vulkan::EncodeSession` (ADR 0055): the session, DPB, bitstream
  buffer, feedback, rate control and recording every encoder shares;
  `PictureEncodeInfo` for a codec's per-picture structures;
  `EncodeLimits<C>`, per-codec rate control and session parameters.
  `H264Encoder` rebuilt on it; `H264EncodeSettings` renamed
  `EncodeSettings`, its H.264 level table moved to `h264_level`;
  `PlaceboStage::new_encoder_frame` renamed `new_h264_frame`.
- `jf_gpu::HevcEncoder`: Main profile, IDR and P pictures with one
  reference, block sizes from the device, the coded size rounded to its
  input granularity and cropped; `hevc_level` picks the Main tier level;
  `PlaceboStage::new_hevc_frame`.
- Tests: the stream decodes on the GPU and with jellyfin-ffmpeg to the
  same pictures, over 35 dB from the input, also over 288 pictures with
  a forced keyframe; CBR near its target.

## P16.9b HEVC output on the GPU path (jf-media)
- `GpuEncode.codec` (`GpuOutputCodec`: H.264 High or HEVC Main) and
  `gpu_encode_settings::output_codec` (`h264`, `hevc`/`h265`); `gpu_encode_settings::h264_settings` renamed
  `encode_settings`; the backend checks the device's HEVC Main encode.
- `gpu_encoder::GpuEncoder` over both encoders; `encoded_hevc`: the
  `hvcC` record from the driver's VPS/SPS/PPS (profile, tier, level from
  the SPS) and length-prefixed samples; fMP4 sample entry `hvc1`.
- Tests: HEVC output fMP4 and TS segments from the H.264 clip and fMP4
  from HDR10 (codec, tag, every picture, keyframes, PSNR), skipped on
  devices without the encode; `hevc` output jobs taken, `av1` declined.

## P16.9c1 AV1 encode (jf-gpu)
- `jf_gpu::Av1Encoder` (ADR 0056): Main profile, key and inter frames
  with one reference, order hints, the sequence header and level
  (`av1_level`, Annex A) the driver writes, each frame a temporal unit;
  `PlaceboStage::new_av1_frame`. Sizes the device would pad (not whole
  blocks of its coded picture alignment) are declined.
- The device's `videoEncodeAV1` feature is enabled when offered
  (`video_features`, also gating VP9 decode as before); AV1 rate
  control and session parameters on the shared encode session.
- Tests: frames decode on the GPU and with libdav1d to the same frames,
  over 35 dB from the input, past 256 order hints after a forced key frame;
  CBR near its target; 192x136 declined. The encode tests share
  `encoded` (the source loop, PSNR, ffmpeg decode); the HEVC long-stream
  test now forces its keyframe at 20, so the picture order count really
  passes 256 (at 100 it never did).
- All encoders decline rate control on devices requiring the frames
  left in each GOP; AV1 quantisers start at 1 (no lossless); the
  reference name is the lowest the device allows; the AV1 level checks
  the frame header rate.

## P16.9c2 AV1 output on the GPU path (jf-media)
- `GpuOutputCodec::Av1` (`av1` jobs) and `GpuEncoder::Av1`;
  `encoded_av1`: the `av1C` record from the parsed sequence header and
  samples without temporal delimiters; fMP4 sample entry `av01`.
- jf-probe's `av1` module is public: `SequenceHeader` (now with tier and
  chroma sample position) and `av1::obus::split`, the one OBU splitter.
- `CodecCapability::frame_alignment` and `is_aligned` (jf-gpu), filled
  for AV1 encode by `vulkan::frame_alignment::av1`, the rule
  `Av1Encoder` checks too: the backend declines AV1 sizes the device
  would pad (1080p on RADV) before the job opens. The capability query
  keeps the encode capabilities it asks for.
- Tests: AV1 output fMP4 segments from the H.264 clip and from HDR10
  (codec, tag, every picture, keyframes, PSNR); `av1` jobs taken, in
  MPEG-TS declined, `vp9` output declined; alignment, OBU and `av1C`
  unit tests.

## GPU path declines burn-in until P16.10
- `GpuTranscode::check` took jobs burning a subtitle in and transcoded
  them without it; it now declines them (picture and text), so ffmpeg
  burns them. Test `gpu_jobs::burnt_in_subtitles_are_declined`.
- PLAN: P16.10 split into a-e (PGS and VobSub decoding, libplacebo
  overlays, burn-in on the GPU path, text through P17.6).

## P16.10a PGS decoding (jf-media)
- `subtitles::pgs_decoder::PgsDecoder` ports ffmpeg 7.1's `pgssubdec.c`
  (ADR 0057) into `subtitles::subtitle_picture::SubtitlePicture`s:
  RGBA bitmaps placed on the presentation canvas, shown until the next
  picture. Damaged input follows ffmpeg without `explode`: stale palette
  slots across epochs, unchecked reads past segment ends, ENOMEM for
  impossible object lengths.
- Test `pgs_decoding`: hand-made `.sup` files against jellyfin-ffmpeg's
  overlay on black, every frame within 1, at four canvas sizes around
  the BT.601/709 switch and with a damaged script; fed a segment or a
  display set per packet.
- ffmpeg 7.1 sources read: `pgssubdec.c`, libavutil `colorspace.h`,
  `imgutils.c`, `mem.c`, libavcodec `utils.c`.

## P16.10b VobSub decoding (jf-media)
- `subtitles::vobsub_decoder::VobSubDecoder` ports ffmpeg 7.1's
  `dvdsubdec.c` (ADR 0057): private data palette and size, SPU
  reassembly, control sequences (HD forms too), 2-bit and 8-bit runs,
  `guess_palette`, cropping to drawn pixels.
- `SubtitlePicture` gains `start_ms` and `end_ms` (`AVSubtitle`'s
  display times; PGS: 0 and `u32::MAX`).
- Tests: unit tests on an SPU from ffmpeg's encoder (times, reassembly,
  runs, palette parsing); `vobsub_decoding` against jellyfin-ffmpeg on
  DVD tracks ffmpeg made from PGS scripts, every frame within 1 with the
  CLI's heartbeat timing. The PGS script builder moved to the shared
  test module `pgs_script`.

## P16.10c libplacebo overlays (jf-gpu)
- `PlaceboStage::upload_overlay` gives an `OverlayImage` (RGBA8 texture,
  straight alpha); `render` draws `Overlay`s (image, rectangle in target
  pixels) as libplacebo target overlays after scaling and tone mapping,
  in the target's colour space (ADR 0057).
- `render` now takes a `SourcePicture` (image, visible rectangle,
  colour, film grain) and the overlay list.
- Measured: jellyfin-ffmpeg 7.1's `overlay` converts RGBA with the main
  input's matrix (red over BT.709: 63/102/240; over BT.470BG:
  81/90/240) and blends in YUV.
- Test `placebo_stage::overlays_are_drawn_in_the_target_colours`.

## P16.10d Burn-in on the GPU path (jf-media)
- `GpuTranscode` burns embedded PGS and VobSub tracks in
  (`SubtitleBurnIn`, ADR 0057): `subtitles::subtitle_timeline::
  SubtitleTimeline` keeps decoded pictures with ffmpeg's `sub2video`
  times, fed from the packets each segment reads alongside the video
  (`segment_window::SideStream`); each picture's bitmaps are uploaded
  once and drawn as overlays.
- `subtitle_scaling::SubtitleScaling` holds Jellyfin's canvas scaling
  rule for both the ffmpeg filters and the GPU placement (pad and crop
  offsets as ffmpeg 7.1's `scale_eval.c`, `vf_pad.c`, `vf_crop.c` round
  them); `fixed_output_size` moved there from `video_arguments`.
- jf-gpu: unspecified colour matrices are BT.601 for libplacebo (an
  unknown system left overlays unconverted); `jf_probe::rescale` is
  exported.
- Test `gpu_burn_in` against jellyfin-ffmpeg running Jellyfin's graph;
  `gpu_jobs` checks which subtitles the GPU path takes.
- Found: the Vulkan H.264 encode sometimes damages a 16x8 block on RADV
  (docs/pitfalls.md); P16.9d added to PLAN.

## P16.9d (part) Encode DPB barrier (jf-gpu)
- `EncodeSession::barriers` makes each encode's reconstruction visible
  to the next (a host wait between submissions is no memory
  dependency).
- The H.264 damaged block narrowed down (docs/pitfalls.md): it comes
  with concurrent use of the video engine by another process, H.264
  only; the barrier does not change it. Still open.

## P16.9d (part) H.264 damage characterised (docs)
- The damaged block is deterministic, not load dependent (the previous
  entry's finding was wrong): the encoder predicts the top 16x8 of
  macroblock (0,0) as black. Reduced to four raw 128x192 frames at
  constant QP; docs/pitfalls.md corrected.

## P17.6a jf-ass crate (ADR 0058)
- Text burn-in will draw with cosmic-text + tiny-skia over the ASS model
  the web client already had (ADR 0058, user left the choice to us);
  `rassa` was not taken (young, single author, two C libraries).
- New L1 crate `jf-ass` (no internal dependencies): jf-web's
  browser-independent ASS modules (script, tags, styled text,
  animation, layout, collisions, transforms, colours, font names) moved
  there unchanged with their tests; jf-web depends on it. Layer table
  (PLAN 3.1, `xtask check-layers`) updated.
- PLAN: P16.11 (trickplay, chapter images) moved to Phase 19 (user
  decision); P17.6 split into a-c.

## P17.6b (part) AssTrack (jf-ass)
- `jf_ass::AssTrack` composes a moment of an ASS track (active events,
  resolved for the time, laid out layer by layer, margin-placed events
  moved out of each other's way and kept in place while they show,
  play resolution to picture scale); the web overlay uses it instead
  of its own copy, and the burn-in rasterizer will.

## P17.6b jf-ass raster backend (ADR 0058)
- Feature `raster` of jf-ass: `AssRasterizer` draws an ASS track into
  cropped straight-alpha RGBA bitmaps for burn-in, only when the frame
  changes (`RasterFrame::Unchanged`/`Empty`/`Bitmap`). `RasterCanvas`
  mirrors jf-web's canvas drawing (shadow, outline with the inside cut
  out, fill with the karaoke split, BorderStyle 3 boxes, Gaussian blur,
  clips, rotations, `\fscx`/`\fscy`) with tiny-skia masks
  (`RasterCoverage`); `RasterFonts` shapes with cosmic-text and sizes fonts as
  libass does (OS/2 Windows metrics).
- `FontAliases` resolves script fonts through fontconfig's alias rules
  (fontconfig-parser), as libass's fontconfig match does; fontdb's own
  generic-family choice is wrong (docs/pitfalls.md).
- `tests/integration/burn_in_compare.rs` compares with jellyfin-ffmpeg's
  `subtitles=` (lit pixels within 7%, mean difference 17-39/255); jf-ass
  dev-depends on itself with `raster` so workspace tests and lints
  cover it. New crates: cosmic-text 0.19, tiny-skia 0.12, ttf-parser
  0.25, fontconfig-parser 0.5.

## P17.6c Burn-in scripts (jf-media)
- `subtitles::burn_in_script::BurnInScript` turns the file a burn-in
  reads into the ASS script ffmpeg's `subtitles=` filter gives libass:
  ASS/SSA as they are; SubRip through ports of libavformat's demuxer
  (`subrip_demuxer`, with the queue's sorting and deduplication in
  `text_packet`) and libavcodec's markup conversion (`html_markup`,
  colour names generated from `ffmpeg -colors` by
  `scripts/gen-ffmpeg-colors.py`); WebVTT through a port of the demuxer
  (`webvtt_demuxer`) and the existing decoder; text decoded by byte
  order mark, then `charenc` (`text_reader`). Other sidecar formats are
  left to ffmpeg.
- testdata/subtitles/burn-in holds tricky SubRip and WebVTT files and
  jellyfin-ffmpeg's `-c:s ass` output for each
  (`scripts/gen-burn-in-oracles.sh`); all six match exactly.

## P16.10e Text subtitles burnt in on the GPU path
- `GpuTranscode::check` takes jobs burning a text subtitle in when its
  file is one `BurnInScript` reads (embedded tracks and `.mks` sidecars
  are extracted as ASS or SubRip; `.srt`, `.vtt`, `.ass`, `.ssa`
  sidecars) and the system has fonts (looked for once).
- jf-media `burnt_subtitles`: `SubtitleBurnIn` (moved from
  `gpu_transcode`) is now `Picture` or `Text`; `BurntSubtitles` holds
  the picture timeline or a `TextSubtitles` (`jf_ass::AssRasterizer` at
  the output size, system fonts plus every file in the attachment
  folder, as libass's `fontsdir`). Frames ask for the moment ffmpeg's
  `subtitles=` gives libass (the frame's time in whole milliseconds,
  truncated); each segment's encode starts with the rasterizer's last
  drawing forgotten (`AssRasterizer::forget`).
- jf-api: the HLS segment route runs `burn_in_files::prepare` before a
  GPU transcode opens, so the cached track or sidecar is found as for
  ffmpeg; playbacks are keyed by their burnt-in subtitle too, so
  changing it within a play session opens a new transcode.
- jf-media depends on jf-ass (`raster`) under its `gpu` feature.
- Tests: `gpu_burn_in::subrip_is_drawn_where_and_when_libass_draws_it`
  (same boxes within a pixel on the same frames as jellyfin-ffmpeg's
  `subtitles=`, 86-94% of its samples), `gpu_jobs` for the check, and
  jf-api `hls_segments::gpu_transcodes_burn_in_a_subrip_sidecar` end to
  end on a server without ffmpeg.

## P17.7a Channel mixing (jf-audio, jf-media)
- PLAN splits P17.7 into a (mixing), b (resampling), c (the transcode
  pipeline) and d (HLS: audio-only jobs and transcoded audio beside
  copied or GPU video).
- jf-audio `ChannelLayout` (ffmpeg's native layouts by mask, names and
  `av_channel_layout_default`), `MixMatrix` (a port of swresample's
  `swr_build_matrix2` with its default levels, normalised for integer
  output only) and `ChannelMixer` (matrix and volume steps in f32 in
  swresample's summation order, including its 5.1/7.1-to-stereo special
  cases).
- jf-media `AudioMix`: the steps Jellyfin's arguments ask ffmpeg for
  (the ADR 0011 `pan` filters, parsed from `DownMixAlgorithm`'s text,
  7.1 in two stages; the boost; then `-ac`).
- `channel_mixing` (jf-media) runs 115 mixes (every algorithm over
  eleven layouts with and without the boost, and plain rematrices)
  through jellyfin-ffmpeg on f32 input: all bit-exact.

## P17.7b Sample-rate conversion (jf-audio)
- jf-audio `Resampler`: a port of swresample's default resampler
  (Kaiser-windowed sinc, beta 9, 32 taps at a 0.97 cutoff and more when
  downsampling, 1024 phases or the exact ratio's numerator, linear
  interpolation between phases when the ratio needs it), with its
  mirrored start and reflected end, fed in any chunk sizes.
- `resampling` (jf-media) converts the harness signal between eleven
  rate pairs at five lengths (short ones included) and compares with
  jellyfin-ffmpeg's `-ar`: bit-exact with swresample's C code
  (`-cpuflags 0`) and within 2.4e-7 of its default SIMD code.

## P17.7c AAC encoding (jf-audio, jf-media)
- oxideav-aac moves from 0.1.7 to its unreleased master as a git
  dependency pinned by commit: 0.1.7 encodes slower than real time
  (an O(N^2) MDCT and bit counting by writing). `NativeAacEncoder`
  now feeds float samples and takes raw access units, the encoder's own
  AudioSpecificConfig and priming, and sets ffmpeg's low-pass.
- ADR 0040's lossy encoder floor, at the user's direction, checks for
  damage instead of likeness to ffmpeg: same lag, length within a frame,
  worst channel within 3 dB and worst 1024-frame block within 6 dB of
  jellyfin-ffmpeg's encoder, a bit rate at most 10 % over the target or
  ffmpeg's own, at least 4x real time in thread CPU time.
  `SignalComparison` gains the worst-block SNR, `TestSignal::Transients`
  (struck notes) joins the steady tones, and `LossyRoundTrip` carries
  ffmpeg's bit rate and the encoding speed. jf-media uses rustix's
  `time` feature for the thread CPU clock.
- AAC encoding is enabled: every case passes (stereo 128 kbit/s 25.1 dB
  against ffmpeg's 24.2; 96 kbit/s 19.7 against 22.3; 5.1 26.7 against
  25.3; transients clean). On a real 3-minute track, outside the repo,
  it measured 20.6/21.1 dB per channel against ffmpeg's 18.8/19.3 at
  128 kbit/s, with no damaged block.
- Researched and set aside: patching 0.1.7 (two fixes, deadzone rounding
  and a bit reservoir, closed the old 2 dB gap but not the speed) and
  porting ffmpeg's encoder (about 6,300 lines of C).

## P17.7d AudioTranscode (jf-media)
- `AudioTranscode` runs one stream as ffmpeg transcodes it for a job:
  native decoder, the cut at `-ss`'s sample, the `-af` downmix filters,
  swresample's rematrix and resampler in its order, the native encoder.
  Packets come out timed in output samples, priming before 0, with the
  encoder's extradata and delay for the muxer. `AudioSource` and
  `AudioTarget` describe the stream and what is asked of it;
  `seek_time` says where to read from (lossy codecs 200 ms early, so the
  first frame is not damaged as ffmpeg's is); `decoder_extradata` takes
  AAC's config out of MP4's `esds` (shared with the conformance cases).
- `SampleClock` ports ffmpeg's decoded-audio timestamps
  (`av_rescale_delta` with its gap reset), which Matroska's millisecond
  times need for a sample-exact cut. `AudioMix::stages` splits the mix
  into the filter stage and swresample's rematrix.
- `audio_transcodes` (jf-media) checks against jellyfin-ffmpeg from the
  same `-ss`: nine float PCM transcodes (downmix filters, swresample's
  downmix, upmixes, 22.05 to 96 kHz) bit-exact with swresample's C code;
  5.1 at 44.1 kHz to stereo AAC at 48 kHz with ffmpeg's packet count and
  times (within a sample) and no more damage than ffmpeg's encode; an
  AAC-in-MP4 source cut with no damage (130 dB against a clean cut,
  where ffmpeg's `-ss` gives 44 dB).


## P17.7e HLS with natively encoded audio (jf-media, jf-api)
- HLS jobs that transcode only the audio (audio-only, copied video) and
  GPU transcodes now encode the audio natively when the target is AAC
  and the source decodes natively (`AudioSegments`, `AudioPlan`, checked
  by `AudioSegments::check` in the remuxer's and the GPU path's
  packaging checks). MP3 output and AAC sources beyond stereo AAC-LC
  stay with ffmpeg.
- Each segment request encodes on its own from a point where the
  resampler's phase is 0 (a multiple of lcm(1024, out/gcd(in, out))),
  four frames before the segment, on one frame grid for the whole file
  (`SampleGrid` snaps Matroska's millisecond times onto it), so the
  joined segments equal a continuous encode. `AudioSampleEntry::
  for_encoded` writes the encoded track's entry; `hls_segment` passes
  the server's audio encoding settings.
- The remuxer's copied video now carries ffmpeg's `-tag:v:0`
  (`video_arguments::hls_tag`: `dvh1` for Dolby Vision clients, `hvc1`
  for HEVC). `seek_time` no longer clamps at 0, which skipped AAC-in-MP4's
  priming packet and left the first segment's start silent.
- Tests: `audio_segments` (jf-media) joins fMP4 and MPEG-TS segments
  each made by a fresh source (5.1 AC-3 at 44.1 kHz to stereo AAC at
  48 kHz; H.264 with 5.1 FLAC downmixed with Dave750; stereo AAC in MP4)
  and compares them with ffmpeg's continuous encode: 54-60 dB per
  channel against ffmpeg's 31-38 dB. `gpu_segments` adds GPU H.264 with
  encoded audio. jf-api's audio-only transcode tests now expect native
  segments; the no-backend test asks for MP3.
- A listening comparison by the user found no audible difference
  between the native AAC and ffmpeg's at 128 and 192 kbit/s.

## P18.1 Importer fixture and source (jf-import, jf-server)
- `scripts/gen-jellyfin-fixture.py` runs the official Jellyfin 10.11.11
  container (Podman, no network) over a small library built from
  `testdata/media` with NFO files (three movies, a series of two
  seasons, an album), drives it through its API (wizard, an admin and a
  restricted viewer, three libraries, a scan, played/favourite/resume
  marks, a rating, a shared playlist, a collection, an edited and locked
  item, uploaded poster and profile images, an API key, display
  preferences) and keeps `testdata/jellyfin-10.11/` (program data
  without logs, the media, and each user's API answers for later
  comparison). Image pulled: `docker.io/jellyfin/jellyfin:10.11.11`.
- New L3 crate `jf-import` (ADR 0059) with `rusqlite` 0.43 (bundled
  SQLite, MIT): `JellyfinSource` reads a private copy of `jellyfin.db`
  (with its WAL), checks the migration history (required moves out of
  the legacy databases; unknown migrations mean a newer Jellyfin),
  learns the old program data path from the root folder and builds a
  `PathMap` (longest prefix; Jellyfin's virtual prefixes and Windows
  paths case-insensitive, Windows separators turned to `/`; `--map
  old=new` for moved folders; a separate `MetadataPath` from
  `system.xml`). `SourceReport` counts tables, item types and
  libraries.
- `jellyfin-rs import <program data> [--config-dir] [--map old=new]...
  --dry-run` prints the report; the import itself arrives with the
  following steps.

## P18.2 Importer: configuration and libraries (jf-library, jf-api, jf-import)
- `jf_library::metadata::from_xml` / `XmlValue`: serde over the XML
  element tree as .NET's `XmlSerializer` writes objects (elements per
  property, wrapper lists, `xsi:nil`), read by the target type, with a
  documented guess for `deserialize_any`.
- `jf_api::JellyfinConfiguration::import`: Jellyfin's `system`,
  `network`, `branding`, `encoding`, `metadata`, `xbmcmetadata`,
  `subtitles` and `livetv` XML into our TOML files through the wire
  DTOs; host-specific settings (metadata and cache folders, the ffmpeg
  binary, the transcode folder) go back to our defaults and are
  reported; `database.xml` and the logging file are left out. A test
  checks that every element in the fixture's files has a field.
- `jf_import::JellyfinLibraries`: `root/default/<Name>` (`options.xml`,
  `.mblink` as a fallback, `<type>.collection`) read with Jellyfin's
  library ids (equal to ours, checked) and media folders mapped; the
  Collections library takes our collections folder; stored into an
  empty library table.
- The `import` command still only reports; it runs every step from
  P18.6 (PLAN updated).

## P18.3 Importer: users and security (jf-db, jf-import)
- jf-db `CopyRows`/`CopyValue` (rows in `COPY` text for chosen columns)
  and `BulkInsert` (one transaction into an empty database: copies,
  then moves identity sequences past the rows, shared with
  `TableImport` as `advance_sequences`).
- jf-import `JellyfinImport::read`/`write` with `ImportTarget`: the
  libraries (now rows, no longer inserted one by one), users with
  permissions as columns, preferences split on `,`, access schedules,
  profile images copied (`FileCopy`, hard link when possible) to where
  uploads go, API keys, devices with hashed tokens (sessions stay
  valid), device options, the three display preference tables merged as
  the controller merges them, and the activity log with its ids.
  Jellyfin's ids and `InternalId`s are kept.
- Tests import the fixture into a fresh database and read it back
  through the repositories.

## P18.4a Importer: items (jf-library, jf-db, jf-import)
- `BaseItems` become `jf_core::Item`s saved through jf-db's item writers
  inside the import transaction (`BulkInsert::save_items`,
  `save_ancestors`), so derived rows come out as a scan writes them.
- The tree is reshaped to ours: media folder `Folder`s left out and
  their children put under the library's `CollectionFolder`, the user
  root under the root, ancestors from the parents; `UserView` and the
  placeholder are not imported, unknown plugin types are reported.
- Kept: ids, names and sort names, presentation keys, overview and
  ratings, dates, `|` lists, provider ids, locked fields, people (with
  the `Person` items' ids), episode, series and track fields, basic file
  facts, remote trailers. User data keys are computed as a scan does
  (`jf_library::build::assign_user_data_keys`); each is one of the keys
  Jellyfin stored user data under.
- `JellyfinSource::target_paths` maps Jellyfin's own folders to this
  server's; libraries use it too.

## P18.4b Importer: media data (jf-db, jf-import)
- `MediaStreamInfos`, `Chapters` and `AttachmentStreamInfos` become
  `ItemMedia` (stream paths mapped, Dolby Vision configuration kept),
  `KeyframeData` `ItemKeyframes`, saved through jf-db's writers in the
  import transaction (`BulkInsert::save_media`, `save_keyframes`);
  `MediaSegments` and `TrickplayInfos` are copied as rows.
- Items' file facts now carry the sidecar list and timestamp, so the
  first scan after an import finds unchanged files and does not probe
  them again (sizes checked against the fixture's files).
- Keyframes, segments and trickplay are tested on a copy of the fixture
  with rows added, since Jellyfin made none there.

## P18.4c Importer: images (jf-import)
- `BaseItemImageInfos` become item images in stored order: pictures in
  Jellyfin's metadata folder are copied (hard-linked when possible) into
  ours and kept as `Uploaded`, artwork beside the media stays as
  `Folder`, remote URLs stay as `Nfo` images; blurhashes and sizes kept.
- Chapter images and trickplay tiles are reported, not copied.
- Tests check the copied files, and folder artwork, remote images and
  backdrop order on a copy of the fixture with rows added.

## P18.5 Importer: user data, playlists and collections (jf-import)
- `UserData` rows collapse onto each item's key here (the row under the
  item's id wins, as in Jellyfin, else the first; live rows beat
  detached ones); placeholder rows are reattached by key or dropped and
  counted; rows of unknown users are dropped.
- Playlist and collection members come from `LinkedChildren`, by item id
  or else by mapped path, first occurrence kept; playlist owner, open
  access and shares from the same JSON (a playlist whose owner is gone
  gets no access rules, noted). User ids are read once by a
  shared `source_values::user_ids`.

## P18.6a `jellyfin-rs import` (jf-server)
- The command now imports: it reports, then (unless `--dry-run`) tries
  the configuration files on a scratch store (so unreadable XML stops it
  before anything is kept), writes the database through `JellyfinImport` (refused unless the database is
  new) and then the configuration XML through
  `JellyfinConfiguration::import`, and prints an `ImportSummary` (rows
  per table, configuration files, what was left out).
- It takes the server's `--datadir`, `--configdir` and `--database-url`
  (same environment variables); Jellyfin's configuration folder option
  is now `--jellyfin-config-dir`, so it is not mistaken for ours.
- `startup_options::data_dir` shares the default data folder logic.
- User guide: docs/importing.md.

## P18.6b Importer end to end (jf-import, jf-library, jf-db, jf-server)
- `imported_installation` (jf-server tests) imports the fixture through
  `ImportSummary::import` (moved into the jf-server library), signs both
  users in with their Jellyfin passwords and compares `/Users/{id}`,
  `/UserViews`, the recursive item listing (ids, names, types, paths,
  provider ids, runtimes, genres, tags, people, user data, image types,
  streams), resume and playlists with the recorded answers; then a scan
  through the app's coordinator must leave the item tables unchanged.
- Moved media takes the ids a scan gives it (`ItemIds`, ADR 0059
  amendment), with links, credits, keys, media, images, user data, list
  members, display preferences and activity entries following;
  `JellyfinImport::item_id`/`moved_ids`, reported in the summary. The
  import step is `jf_server::import_installation`.
- Import fidelity: folders' `Unknown` media type, empty roles, missing
  last-refreshed dates and uncredited `Person` items stored as a scan
  here would.
- Found by the comparison: the playlists folder and playlists were
  hidden from users limited to some libraries (jf-db restrictions); scans
  rewrote `date_created`, ranked album artists in path rather than
  sort-name order, and grouped series by the library's metadata language
  only (now the series', the library's, then the server's; jf-library).
- Left for P18.6c: Jellyfin shows the playlists folder through a
  per-user `UserView`; the test ignores that view's id and type.

## P18.6c: the playlists view as Jellyfin shows it

- `jf_api::playlists_view`: the playlists folder is listed in
  `/UserViews` as a `UserView` of each user's own, with
  `GetNamedView`'s `38_namedview_` id (checked against both recorded
  fixture users), `CollectionType` `playlists`. Made on request, never
  stored: reads (`item_list::visible_item_or_view`: item, intros,
  trailers, special features, images) resolve it for its user, writes
  answer 404, and as `parentId` it stands for the folder
  (`item_list::parent`/`ancestor_id`: items, filters, by-name lists,
  years, next up, latest, resume, search, movie suggestions). Its counts
  are the folder's.
- The end-to-end comparison now checks the view's id and type too.
- Phase 18 (importer) is done.

## ADR 0060: no remote metadata providers

- Records the project's decision that metadata comes only from the *arr
  managers' NFOs, local artwork and embedded tags: no remote providers
  or Identify flow, not even opt-in. ADR 0001 and PLAN.md had recorded
  them as optional and off by default (Phase 19); PLAN.md section 1,
  Phase 13 and Phase 19 now say otherwise. No code had been built for
  them.

## ADR 0061: plugins as separate processes

- Records the plugin design, for Phase 19: plugins are separate
  processes using a complete event feed (and optional signed webhooks)
  and the public API, registering a settings schema the dashboard renders
  as a page; `/Plugins` and `/Packages` answer from the registrations. No
  in-process plugins (no native libraries, no WASM runtime). LDAP, OIDC
  and SSO sign-in become built-in Phase 19 features.

## P19.1a: trickplay storage and serving

- `jf_core::TrickplayInfo` (sheet count, folder name), `trickplay_dir`
  and `trickplay_data_dir` (Jellyfin's layouts); jf-db
  `TrickplayRepository` (`Database::trickplay`).
- `GET /Videos/{itemId}/Trickplay/{width}/tiles.m3u8` and
  `.../{index}.jpg` (jf-api `trickplay_routes`), the `Trickplay` DTO
  field (`MediaBatch::load_trickplay`), and the master playlist's
  `#EXT-X-IMAGE-STREAM-INF` lines (`MasterPlaylist.trickplay`).
- `ApiRoute::mount_path` mounts a parameter with a fixed suffix
  (`{index}.jpg`) as one parameter, which axum's router needs.
- The importer copies Jellyfin's trickplay sheets from its data folder
  under the items' ids here (`TrickplayFiles`).
- Phase 19 planned: P19.1a-d trickplay and chapter images.

## P19.1b: trickplay frame pass

- ADR 0062: a thumbnail is any picture shown in its interval; the
  interval's first keyframe is decoded alone, an interval without one
  decodes forward from the keyframe before it. Our design, not
  Jellyfin's full decode per width.
- jf-media `sample_point` (windows, sample points, Jellyfin's
  thumbnail size), `GpuFrameSampler` (native demux, Vulkan decode,
  libplacebo scaling and tone mapping, RGB readback, all widths from one
  decode) and `FfmpegFrameSampler` (one `-skip_frame nokey` run with
  the widths stacked, seeks for intervals without a keyframe).
- jf-images `TileSheet` (row-major cells, full-size sheets, JPEG) and
  jf-core `sheet_bandwidth` (Jellyfin's formula).
- Benchmark example `frame_sampler_bench`: on a 3-minute 1080p H.264
  clip, Jellyfin's command takes 2.99 s and 32.9 s of CPU time; the GPU
  sampler 0.55 s and 0.18 s; the ffmpeg sampler 1.1 s and 1.2 s.

## P19.1c1: trickplay generation

- jf-media `trickplay_generator` (probe, plan, GPU then ffmpeg, every
  missing width from one pass) and `TrickplaySheets` (sheets encoded as
  they fill; a point without a picture repeats the one before). Both
  samplers now hand pictures over in point order (the ffmpeg one seeks
  inline while its keyframe run waits), so a film's thumbnails are never
  all in memory. `ToneMapping::tonemapx_filter` shared with the ffmpeg
  arguments.
- jf-api `trickplay_refresh` (`RefreshTrickplayDataAsync`: eligibility,
  library switch, replace, import, write, prune), `TrickplayImagesTask`
  ("Generate Trickplay Images", daily 3:00), `TrickplayQueue` fed by the
  scan change hook and `POST /Items/{id}/Refresh` (`regenerateTrickplay`).
- jf-db `TrickplayRepository::videos`, `videos_under`, `delete_item`.

## P19.1c2: trickplay upkeep

- jf-library `extracted_data`: a scan that finds a video's write time
  changed (`ScannedItem::file_changed`, set while planning probes) drops
  its trickplay rows and both folders (Jellyfin's
  `DeleteExternalItemDataAsync`); items a scan removes lose their
  data-folder trickplay folder.
- jf-api `trickplay_refresh::move_sets` and `TrickplayMoveTask`
  ("Migrate Trickplay Image Location", Maintenance, no triggers): sets
  moved to where the library keeps them, across file systems by copying.
- jf-core: `trickplay_dir` takes Jellyfin's `DataPath`;
  `ServerPaths::internal_data_dir_of`.

## P19.1d1: chapter pictures stored and served

- jf-core `ChapterImage` (path, write time) on `Chapter`; jf-db stores
  and loads it, `save_chapter_images` sets a video's, and `save_media`
  keeps the stored picture of a chapter at the same start (a probe
  brings none).
- jf-api: `ChapterInfo` gets `ImagePath`, `ImageDateModified` and
  `ImageTag` (Jellyfin's tag: the MD5 of the item's path and the
  picture's ticks); `/Items/{id}/Images/Chapter/{index}` serves the
  chapter's picture from its row.

## P19.1d2: chapter picture extraction

- jf-media `chapter_pictures` (one picture per chapter time from the
  trickplay samplers, display size, JPEG as each comes; GPU then
  ffmpeg). `SamplerBackends` and `SamplingError` moved out of
  `trickplay_generator` to be shared; jf-images `rgb_jpeg::encode`.
- jf-api `chapter_image_refresh` (`RefreshChapterImages`: eligibility,
  average gap, run time stop, links to pictures on disk, extraction,
  dead pictures deleted), `ChapterImagesTask` ("Extract Chapter Images",
  daily 2:00, at most 4 h, `chapter-failures.txt`), and the
  `PictureQueue` (renamed from `TrickplayQueue`) refreshing chapter
  pictures of scanned videos.
- jf-library: a changed file loses its chapter pictures too.
- jf-core: `ServerPaths::item_metadata_dir` (three copies replaced),
  `metadata_dir_of`, `IMAGE_EXTENSIONS`.

## P19.1d3: dummy chapters, chapter names, imported chapter pictures

- jf-library `ChapterSettings` (`DummyChapterDuration`, `UICulture`,
  carried through `ScanConfig`, `ScanSettings` and `ProbeOptions`):
  a probed video without chapters gets dummy ones; unnamed or
  time-named chapters get the localized "Chapter N".
- jf-import copies Jellyfin's chapter pictures into the item's chapters
  folder and keeps their rows' picture and date; missing ones are noted.

## P19.2a: server events

- PLAN.md gains the P19.2 sub-steps (plugins as separate processes).
- jf-api `ServerEvent` (types after Jellyfin's Webhook plugin's
  notification types; small payloads, ids in `N` form) and `EventHub`
  in `AppState` (numbered, timestamped, a broadcast channel and a ring
  of the last 1024 for resuming). Published from the scan change hook
  (one event per item; `ChangedItem` gains the item's name), playback
  reports, user data saves (with Jellyfin's save reason), user changes,
  sign-ins, sessions and finished tasks.

## P19.2b: the event feed

- `/rs/Events` (jf-api `event_feed_routes`): a WebSocket for
  administrators; `Hello` (run instance, last number, missed), the kept
  events after `After` when resuming, then live events filtered by
  `Types`; `Missed` when a slow reader lags; pings and closes on
  shutdown. Jellyfin's WebSocket middleware lets this path through to
  its route. `EventHub` gains a per-run instance id.
- `docs/plugins.md` documents the feed and the event types.

## P19.2c1: webhooks

- Migration 0030 `webhooks` and jf-db `WebhookRepository`.
- jf-api `WebhookDelivery` (in `AppState`, fed by `run_webhooks`, a
  supervised task): each enabled webhook has a queue of 1024 and its own
  task posting events in order, signed (`X-Webhook-Signature:
  t=<unix>,v1=<HMAC-SHA256 hex of "<t>.<body>">`, plus
  `X-Webhook-Delivery`), retried after 1, 10 and 60 seconds on no
  answer, 5xx, 408 or 429; redirects not followed. A reload keeps
  unchanged webhooks' tasks and cancels those of changed or removed
  ones (mid-retry too); shutdown cancels all. `/rs/Webhooks` lists,
  creates, replaces, deletes and test-posts them for administrators; the
  secret is shown only in the answer that set it.
- Dependency: `hmac` 0.13 (already in the tree through other crates),
  now used by jf-api with `sha2`, `hex`, `reqwest` and `rustls`.

## P19.2c2: the Webhooks dashboard page

- jf-web `webhooks_page` (`/web/dashboard/webhooks`, in the dashboard's
  list after API keys): every webhook with its URL, events and state;
  Test (the outcome shown in the answering page), Enable or Disable,
  Delete (asked first); a form adding one with a box per event type, the
  new secret shown once in the answering page. Strings of our own
  (`Rs...`) in `strings/own/en-us.json`.
- `GET /rs/Events/Types` lists the event types (jf-web cannot see
  jf-api's list).
- The form and Test post to the page's own address, answered with the
  page (`Cache-Control: no-store`, it may hold the secret); settings the
  API refuses keep the form filled with a notice (422).
- `POST /rs/Webhooks/{id}` now keeps absent fields, so Enable and
  Disable send only `Enabled` and cannot undo another edit.

## P19.2d: plugin registration and `/Plugins`

- Migration 0031 `plugins`; jf-db `PluginRepository` (register as an
  upsert keeping configuration, image and state, reporting the previous
  version; enable, configuration, image, delete).
- jf-core `SettingsSchema`: a plugin's settings as an ordered array
  (`String`, `Integer`, `Number`, `Boolean`, `StringList` with labels,
  defaults, choices, bounds, lengths, secret, multiline), checked when
  registered; configuration read with defaults filled and stale values
  dropped, written checked (unknown keys ignored, as Jellyfin's
  deserializer does). An array, not a JSON Schema object, because jsonb
  and serde_json do not keep key order.
- `/rs/Plugins` (register, list, get, image upload: PNG, JPEG, WebP or
  GIF checked by magic bytes, no SVG); Jellyfin's nine `/Plugins`
  endpoints answer from the registrations (versions compared as
  `System.Version`, manifest in `meta.json`'s shape).
- Events `PluginInstalled`, `PluginUpdated`, `PluginUninstalled`
  (Webhook plugin names), `PluginEnabled`, `PluginDisabled`,
  `PluginConfigurationChanged` (ours).
- Registrations of one plugin take a transaction-scoped advisory lock,
  so concurrent ones report the right previous version (one
  `PluginInstalled`); enable, disable, uninstall and configuration
  writes are conditional (`enabled <> $3`, `version = $2`,
  `IS DISTINCT FROM`) and publish only on a real change. Versions are
  stored as .NET writes them back.

## P19.2e: packages and repositories

- jf-api `package_routes`: Jellyfin's six `/Packages` and
  `/Repositories` endpoints. Packages are the registered plugins (one
  version each, repository "Registered plugins"), found by name (any
  case) or `assemblyGuid` (which wins, as `FilterPackages`); installing
  a registered plugin is a no-op 204, anything else (another version,
  any `repositoryUrl`, an unknown name) a 404, a malformed version a
  400; cancelling is a 204 (400 for a malformed id). The repository
  list is stored in the server configuration (`Enabled` true when
  absent, a `null` body refused) and never fetched.

## P19.2f1: plugin settings pages for jellyfin-web

- `/web/ConfigurationPages` lists a page per registered plugin with
  settings; `/web/ConfigurationPage?name=` serves it, generated from
  the schema (jf-api `plugin_settings_page`: jellyfin-web's
  `data-role="page"` form with `emby-*` fields, plugin text escaped,
  `$` too so `translateHtml` leaves it), and the shared controller
  module `assets/plugin-settings.js` that fills and saves the fields
  through `ApiClient.getPluginConfiguration` and
  `updatePluginConfiguration`. P19.2f is split into f1 and f2.

## P19.2f2: the dashboard's plugin pages

- jf-web `plugins_page` (`/web/dashboard/plugins`, after Webhooks in
  the dashboard list): each registered plugin with its image, version,
  developer, state and description; Settings, Enable or Disable,
  Uninstall (asked first), through Jellyfin's `/Plugins` endpoints.
- jf-web `plugin_page` (`/web/dashboard/plugins/{id}`): the settings
  form drawn from the schema (`ConfigForm` uses fixed translation keys,
  so plugin settings get their own small renderer with its markup);
  secrets never rendered (the schema now refuses a `Secret` with
  `Multiline` or `Choices`) and kept when left empty, lists one entry
  per line, numbers as text fields (a refused entry comes back as
  typed; `4.0` read as whole), hidden `shown` markers so a save only
  changes the settings the form drew, a refused save answered 422 with
  the typed values; save answers are `no-store`.

## P19.2g: an example plugin

- `examples/notifier` (crate `example-notifier`, a workspace member with
  its own layer row and no internal dependencies): registers with a
  settings schema (chat webhook URL, event types, prefix), opens the
  feed before reading its settings (so no change slips between),
  re-reads them on its own `PluginConfigurationChanged` and on
  `Missed`, pauses and resumes on its own `PluginDisabled` and
  `PluginEnabled` (from the event, not a re-read that could race),
  resumes the feed with `Instance`/`After` (moved only by handled
  events, so a drop mid-replay loses nothing), retries registration and
  the feed with a doubling wait (gives up on a 4xx), sends its key in
  the `Authorization` header (not the URL), skips a message that is not
  JSON, and posts `{"text": ...}` to the webhook (WSS through rustls). jf-server's `example_plugin` test runs it against a live
  server (the `web_socket` fixture, now shared). `docs/plugins.md`
  gains "Writing a plugin". P19.2 (plugins as separate processes) is
  complete.

## Test databases from a template

- `#[sqlx::test]` timed out (`PoolTimedOut`) under load: it migrates a
  database per test and shares one 20-connection pool per test program.
  New test-support crates `jf-test-database` (`run`) and
  `jf-test-database-macros` (`#[jf_test_database::test]`) migrate once
  into a template database per migration set, copy it for each test,
  give each its own pool and drop it afterwards (a `Drop` guard, so also
  after a panic). All 471 database tests use it; jf-server's run went
  from about 90 s to 23 s with no timeouts at 16 threads. Notes in
  `docs/pitfalls.md`.

## P19.3 planned: ADR 0063, external sign-in

- The user chose LDAP first, then OIDC (no SAML); identities linked by
  the provider's permanent id (never a name or email); existing local
  accounts linked only by an administrator; optional accounts made on
  first sign-in with group rules; Quick Connect for clients without a
  browser. PLAN gains sub-steps P19.3a-h.

## P19.3a: sign-in providers

- Migration 0032: `sign_in_providers` (kind `Ldap`/`Oidc`, name,
  enabled, jsonb settings, write-only secret) and `user_identities`
  (provider, permanent subject, user; one subject per user per
  provider). jf-core `SignInSettings` (`LdapSettings`, `OidcSettings`,
  PascalCase with defaults, unknown fields refused): LDAP needs TLS
  (`ldaps://` or StartTLS) unless `AllowPlaintext`; OIDC issuers are
  `https://` except on this machine (`localhost`, `127.0.0.1`, `[::1]`),
  both parsed with `url` (no user information, query or fragment, so
  `http://localhost:1@evil.example` is refused); text is trimmed,
  settings must be an object, LDAP filters must balance. jf-db `SignInProviderRepository`
  (providers, link/unlink/lookup). jf-api `/rs/AuthProviders` (GET, POST,
  GET/POST/DELETE by id; kind fixed; absent fields kept; secrets only as
  `HasSecret`); `/Auth/Providers` lists Default, then enabled providers by name (as
  Jellyfin orders them), each by its GUID.
  A user whose provider is not the default was already refused a local
  password; that refusal now spends a password check too (same timing).
  `docs/sign-in.md` started.

## P19.3b: LDAP sign-in

- jf-auth `LdapDirectory` (`ldap3` 0.12 with rustls/ring, no native
  TLS): connects (StartTLS when set, 10-second timeouts), binds as the
  search account (or searches anonymously), searches with the escaped
  name (size limit 2: none or several refuse), reads the subject
  (text, or hex for a binary `objectGUID`), user name and `memberOf`,
  then binds as the entry with the password. An empty password is
  refused before connecting (unauthenticated binds succeed).
- `authenticate_by_name` routes by the user's provider: Default checks
  the local password; an enabled LDAP provider asks its directory and,
  the first time, links the entry's subject to the user (an
  administrator chose the provider: ADR 0063 amended); anything else is
  refused after a full-cost password check. A name with no local user
  asks the enabled LDAP providers oldest first and signs in the user
  linked to the entry, if that user still uses the provider.
- After review: a three-way verdict (valid, invalid, unavailable) so a
  directory outage or a link to sort out refuses without counting
  towards the lockout; the first-sign-in link needs the entry's user
  name to be the user's own; `AllowedGroup` enforced; a 15-second budget
  per check; `sizeLimitExceeded` (several entries) refuses; a password
  check is spent on every external path (no timing difference); the
  provider is recorded after a local sign-in only when the user named
  none (as Jellyfin).
- New test-support crate `jf-test-ldap`: an in-process LDAP directory on
  `ldap3_proto` (MPL-2.0; simple binds, equality/presence/and/or/not
  filters, unauthenticated binds like real servers).

## P19.3c: accounts at first sign-in, group rules

- With `CreateUsers`, a person a directory vouches for who is linked to
  nobody gets a user at their first sign-in: named by the directory's
  user name, signing in through the provider, linked to the entry, an
  administrator when in `AdminGroup`; refused when the name is taken
  (an administrator links them). jf-auth `sign_in_by_name` returns
  `SignedIn { user, created }` (`authenticate_by_name` wraps it); the
  login route logs and announces a made user (`UserCreated`).
- `AdminGroup` is followed at each LDAP sign-in that passes the access
  checks (not at a password check): jf-db `set_administrator` sets
  administration with content deletion and remote control, and locks
  the administrators while counting so the last is never demoted.
- After review: the user and its link are made in one transaction
  (jf-db `create_linked_user`), and a sign-in that loses a race to make
  the same person uses the winner's user; `DirectoryEntry::is_member`
  is shared by the allowed and administrators' groups.

## P19.3d: linking by an administrator, provider passwords

- `/rs/Users/{userId}/Identities` (GET, POST, DELETE `/{providerId}`,
  administrators): POST takes `Username` (an LDAP provider looks it up
  as the search account, jf-auth `look_up_entry` and
  `LdapDirectory::look_up`) or `Subject`; linking also makes the
  provider the user's and unlinking gives them Jellyfin's default
  provider back, each in one transaction (jf-db `link_user`,
  `unlink_user`; 409 for a conflict).
- A user whose provider is not the default (jf-auth
  `uses_local_password`) cannot change or reset a local password
  (`PasswordChangeError::KeptByProvider`, 403, checked before the
  current password is asked of the directory), is offered no
  forgot-password PIN, and has `HasPassword` true (as Jellyfin answers
  for other providers).
- The current-password check of `/Users/Password` moved into its own
  function (length).
- After review: linking removes the local password and unlinking needs
  a new one (`{NewPw}`, jf-auth `hash_password`), so unlinking never
  leaves a user signing in with an empty or forgotten password; unlink
  matches the user's provider id however it is written (dashes, case)
  and repairs users of a deleted provider; the same link again
  succeeds; identities carry their provider's name (one query).

## P19.3e: sign-in dashboard pages

- `POST /rs/AuthProviders/{id}/Test`: an LDAP provider's connection
  (connect, search account, base DN read; jf-auth `check_connection`)
  or a name looked up; answered `{Success, Message, Entry}`.
  jf-test-ldap answers base-scope searches (noSuchObject for a base
  nothing is under).
- jf-web `sign_in_page`: Dashboard, Sign-in providers (list, Enable or
  Disable, Delete asked first, add LDAP or OIDC), a provider's page
  (fields per kind from one table, the secret never shown and kept when
  blank, refusals shown with the server's reasons, a test of the saved
  settings, answers `no-store`). `sign_in_tab`: a user's Sign-in tab
  (identities with unlink and the new password, a link form; a
  provider without an identity can be left too); the Password tab says
  a provider keeps the password. jf-web `ApiClient` gains
  `post_or_problems` and `delete_or_problems` (a 400's
  `ValidationProblemDetails` messages).
- jf-server page test helpers are `pub(crate)` for the new
  `sign_in_pages` test file.

## P19.3f: OpenID Connect core

- jf-auth `OidcClient`: discovery (issuer must match, endpoints https
  or local http, kept an hour, keys fetched again once for an unknown
  `kid`), the authorization code flow with PKCE S256, `state` and
  `nonce` (sign-ins under way kept in memory ten minutes, used once,
  bound to the browser by a secret for a cookie, at most 10 000 with
  the oldest forgotten), the RFC 9207 callback `iss` check, the token
  request (HTTP Basic with form-encoded id
  and secret, or a public client), ID token checks (`iss`, `aud`,
  `azp`, `exp`, `iat`, `nonce`) and userinfo for missing claims (same
  `sub`); answers read up to 1 MiB, no redirects followed.
- `JsonWebKeySet`: JWS verification with ring (RS*, PS*, ES256/384,
  EdDSA; never `none` or HMAC); no OpenID Connect or JWT library (ADR
  0063 amended: the subject is the provider's `sub`).
- `start_oidc_sign_in` / `finish_oidc_sign_in`: the allowed group, then
  `external_sign_in::vouched_user`, now shared with LDAP (linked user;
  a first link by name only for LDAP, whose names are the directory's;
  or a new user when the name is free), the access checks and
  `login::complete_sign_in` (split out of `sign_in_by_name`). A claimed
  OIDC name never links an existing user: administrators link by `sub`.
- `jf-test-oidc`: an in-process provider (discovery, token with PKCE
  and Basic, JWKS, userinfo; RS256 with a test-only key or ES256; one
  `Tamper` at a time) for the tests.

## P19.3g: OpenID Connect in the web client

- jf-api `/rs/SignIn` (anonymous): `GET Providers` (enabled OIDC
  providers), `POST Oidc/{providerId}/Start` (`ReturnTo`; throttled;
  answers the provider address and the browser binding), `POST
  Oidc/Finish` (state, code, `Iss`, binding; answers
  `AuthenticateByName`'s session plus `ReturnTo`, logs a made user;
  refusals count for the throttle and are logged as failed logins).
  `AppState.oidc` holds the `OidcClient`.
- OIDC settings gain a required `RedirectUri` (the address registered
  at the provider): the redirect address is never built from the
  request's `Host`. Sign-ins under way are capped at 100 per client
  address, and ended ones leave the queue at once.
- jf-web: "Sign in with {name}" buttons on the sign-in page, the start
  (binding in the `jf_oidc` cookie, device id kept) and the callback
  (token cookie as a password sign-in; refusals, provider errors and a
  missing cookie show the sign-in page with a message). The binding
  cookie is read as base64url (the header-safe check refused `_`, so
  about half of all sign-ins failed).
- `OidcClient` builds the token request's form before awaiting (the
  serializer is not `Send`, which handlers need).
- No jellyfin-web credentials page: jellyfin-web is not served here
  (ADR 0032), and another origin's storage cannot be written (ADR 0063
  amended).

## Style: function length is advisory

- User decision (2026-12-10): `clippy.toml` `too-many-lines-threshold`
  60 → 100, and `too_many_lines` no longer fails the pre-commit clippy
  run (`allow` in `[workspace.lints]`). An advisory run (`-W
  clippy::too_many_lines`, AGENTS.md) lists new long functions; STYLE.md
  [Modules] says to split only where a part has its own job, and to
  keep tables, struct literals, route lists and markup whole.
- The five long functions with a written reason keep it as
  `#[allow(..., reason)]` (an `expect` would be unfulfilled now); two
  exemptions under 100 lines were removed.

## P19.3g2: linking one's own OIDC identity, testing OIDC providers

- jf-api (signed in): `POST /rs/SignIn/Oidc/{providerId}/Link` begins a
  sign-in that remembers the user; `Finish` then links the person
  (`{Linked: true, ReturnTo}`, no session) only when its request is
  signed in as that user, with `AllowedGroup` applied and 409 when
  linked otherwise. `DELETE .../Link` unlinks (409 when that provider
  keeps the password: jf-db `unlink_own`), `GET /rs/SignIn/Identities`
  lists the caller's links.
- An OIDC link alone signs its user in (they keep their password);
  LDAP links still need the directory as the password provider
  (`Vouched::requires_provider`, ADR 0063 amended). A behaviour change:
  an identity left behind when an administrator set a user's provider
  back to the default now signs them in; unlinking revokes.
- Review fixes: linking asks for the current password (a stolen
  session token must not add a lasting way in) and sends `prompt=login`
  (no riding a provider session someone else left); the identities list
  shows the linked `Subject`; `link_user` locks the user row first, as
  `unlink_own` does; provider ids compare as GUIDs in any form; a
  Finish signed in as another user is 403.
- `/rs/AuthProviders/{id}/Test` tests OIDC providers: discovery and
  keys fetched afresh (`OidcClient::check`), answering the issuer, the
  key count and whether there is a userinfo endpoint; the dashboard
  shows them and leaves out the name field for OIDC.
- jf-web: Settings, Sign-in (`/web/settings/sign-in`) with Link and
  Unlink per enabled OIDC provider; the callback returns a link to it.
- `AppState::new` takes back the image service set-up split out only
  for the old length limit.

## P19.3h: sign-in setup guides, approving Quick Connect codes

- docs/sign-in.md "Setting up": LDAP (OpenLDAP with the memberof
  overlay, Active Directory with objectGUID and nested groups through
  the filter, LLDAP) and OpenID Connect (the common registration, then
  Authentik, Keycloak with a group mapper, Authelia's client YAML), and
  Quick Connect for other apps. Provider-side details are starting
  points; the guide sends the reader to the dashboard's Test.
- jf-web Settings, Quick Connect (`/web/settings/quick-connect`): a
  signed-in user enters an app's code and approves it
  (`/QuickConnect/Authorize`). The web client had no such page, and
  people who sign in only through OpenID Connect have no password for
  the apps. It checks `/QuickConnect/Enabled` first (the API's
  "disabled" is a 401, which the web client reads as signed out), and
  takes posts from its own origin only.
- jf-auth: Active Directory's binary subject attributes (`objectGUID`,
  `objectSid`) are always hex, also when their bytes happen to be valid
  UTF-8 and ldap3 returns them as text.

## Sign-in guides checked against current provider docs

- docs/sign-in.md "Setting up" checked against each provider's own
  documentation and source (December 2026: OpenLDAP 2.6.16, Windows
  Server 2025, LLDAP 0.6.4, Authentik 2026.11, Keycloak 26.8, Authelia
  4.39.28). Fixed: OpenLDAP's memberof overlay is no longer deprecated
  (2.6.8) and covers `groupOfNames` by default only; Windows Server
  2025 requires LDAP signing by default; LLDAP's LDAPS is off until
  enabled; Authelia needs `jwks` and `hmac_secret`, and since 4.39 sends
  the user name and groups in userinfo only. Added: Authentik's
  authorization flow and subject mode, Keycloak's mapper defaults and
  the `microprofile-jwt` trap, and that `AllowedGroup` applies to
  administrators too.
- Confirmed in our code: discovery trims the issuer's trailing slash,
  the Basic client credentials are form-encoded (RFC 6749), the LDAP
  search names `memberOf` and the subject attribute (operational
  attributes), attribute names match in any case, and both TLS clients
  use the system's trust store.

## Response compression at level 5

- `jf-server` compression used each codec's library default, tuned for
  files compressed once: Brotli 11, which on a 2 MB JSON answer took
  934 ms against 16 ms at level 5, for an answer 18 % smaller (zstd 5:
  11 ms). All three codecs now compress at level 5. Found while
  planning the reverse-proxy guide (P20.1), where nginx faces the same
  choice.

## P20.1a: nginx over the Unix socket

- docs/reverse-proxy.md: the server's systemd unit (socket in
  `/run/jellyfin`, group access), nginx.conf for the whole server
  (workers, shutdown timeout for QUIC, `quic_bpf`, TLSRef 6.0
  intermediate TLS with X25519MLKEM768, `quic_gso`, `quic_host_key`,
  Brotli and gzip at level 5), the site (an `upstream` block for
  keepalive, HTTP/2 and HTTP/3 with `Alt-Svc`, unbuffered proxying,
  the WebSocket location), sysctls (QUIC socket buffers, BBR with fq),
  checking, and nginx over TCP. What is left out and why: OCSP stapling
  (Let's Encrypt ended OCSP), 0-RTT (replay), `quic_retry`, HTTP/2 to
  the upstream, compressing the server's answers again, `proxy_cache`.
- Tested with nginx 1.31.11 built against OpenSSL 4.1.1 (native QUIC
  API) and ngx_brotli, curl 8.23 as the client, the guide's own config
  extracted from the document: HTTP/1.1, 2 and 3; 206 ranges; a 285 MB
  direct stream at the socket's own speed on all three; HLS during a
  transcode; 4.5 MB uploads; the WebSocket; the server's Brotli passed
  through; the client's address (a forged `X-Forwarded-For` replaced);
  `LocalAddress` with `EnablePublishedServerUriByRequest`.
- Found by the tests:
  - HTTP/3 requests have no `Host` header, so `$http_host` is empty
    there and `$host` lacks the port: `X-Forwarded-Host` is
    `$host:$server_port` (the server drops 443 for https).
  - `quic_bpf` fails to start without root.
  - QUIC socket buffers need `rcvbuf=`/`sndbuf=` on the listen line
    (nginx sets none), capped by `net.core.rmem_max`.
  - The API read request bodies up to axum's 2 MB default, so a
    1.5 MB image (base64) was refused with 413. Jellyfin keeps
    Kestrel's 30 000 000 bytes; `jf_api::api_router` now does too.
- Review fixes: the WebSocket location set its own `proxy_set_header`
  lines and so dropped `Host` and the forwarded headers (every
  WebSocket session would have looked local); all headers now sit at
  server level with a `map` for `Connection`, checked by capturing the
  headers on the socket. Added: a default server that rejects unknown
  names over TCP and QUIC, systemd hardening (tested with GPU
  transcoding), notes for OpenSSL before 3.5, distribution Brotli
  packages, certificate reloads, and nginx over TCP across hosts.
- PLAN P20.1 split into a (nginx), b (Traefik), c (PostgreSQL).

## P20.1c: the PostgreSQL guide; `/health` follows the database

- P20.1b (Traefik) dropped by the user: no Unix-socket upstream, a 60 s
  read timeout that cuts slow uploads, WebSockets over HTTP/1.1 only.
- docs/postgresql.md: what the server needs (PostgreSQL 19, `pg_trgm`
  as a trusted extension, a role that only owns its database),
  `DATABASE_URL` over a socket (`?host=` with sqlx), host installs with
  peer authentication, the official image (the volume at
  `/var/lib/postgresql` since 18, socket shared with the host), tuning
  starting points, the server's own backups vs `pg_dump`, restore,
  minor and major upgrades.
- Tested with `postgres:19` in Podman: the container setup, the server
  over the shared socket as a non-superuser owner, a dump taken while
  the server ran and restored with `pg_restore -j` (library, played
  state and tokens intact), a PostgreSQL restart under the running
  server, the container upgrade steps (`pg_dumpall` from a separate
  container over the shared socket, restored into a fresh volume) with
  19 standing in for 20. Not tested: peer authentication on a host, a
  real major upgrade.
- Found by the tests:
  - The official image trusts every connection on its socket. Shared
    with the host, any local user could connect as any role:
    `POSTGRES_INITDB_ARGS=--auth-local=scram-sha-256
    --auth-host=scram-sha-256` closes it, and initialization still
    works.
  - `pg_restore --jobs` cannot read standard input.
  - With passwords on the socket, `docker compose exec` commands need
    `PGPASSWORD` from the secret file.
  - A `pg_dumpall` restore sets the superuser's password to the old
    cluster's; with a different password file psql's next `\connect`
    fails and the restore stops partway. Keep the same file.
  - The image's socket answers during first-start setup; a TCP
    `pg_isready` waits for the real server.
  - `/health` said `Healthy` with the database gone, while every API
    call failed. Jellyfin's checks the database
    (`DbContextFactoryHealthCheck`): ours now takes a pooled connection
    (`Database::check_connection`, which sqlx pings) and answers 503
    `Unhealthy`, with ASP.NET's no-cache headers, tested by closing the
    pool. A pool busy past its acquire timeout counts as healthy, so
    load does not get the server restarted.

## P20.2: entity tags on images

- Most of P20.2 was already in place: immutable web assets and page
  ETags (P15.6c), `Last-Modified` and 304 on files. Images copied
  Jellyfin's 304 rule (only for an `If-Modified-Since` over a year old),
  so a browser revalidating an untagged image (a user's avatar)
  downloaded it again each time.
- jf-api `image_routes`: a weak `ETag` per served file (path, size,
  modification time; each format and width is its own file, so `Vary:
  Accept` stays right) and 304 for a matching `If-None-Match` or `*`,
  with the caching headers. Not sent with `no-cache`. Requests without
  `If-None-Match` get Jellyfin's answer unchanged.
- HLS segments get no caching: a player does not fetch one twice.
- PLAN: P20.3 (compression, P15.6c) and P20.4 (keyframes, P11.1) marked
  as done earlier.

## P20.5: dropped (segment reuse)

- Mapped how segments are made: remuxed and GPU segments are made one
  at a time on request and never stored; ffmpeg jobs write per-session
  files, restart on seeks and change presets with load. A cache would
  save little (remuxing again costs about as much as reading back; GPU
  segments are cheap; ffmpeg runs cannot be mixed) and would hold
  gigabytes per title for a second viewer with the exact same profile.
  Dropped by the user.

## P20.9a: the rustpiped client

- rustpiped's integration guide for media servers (2026-12-10) fixes the
  contract; ADR 0010 notes what it says, corrects two earlier
  statements (500 is unplayable, not retried; playlists last 2 h), and
  records the presentation chosen (a TV-shows library per linked user:
  channels as series, a season per year, items as episodes). PLAN
  P20.9 split into a–h.
- jf-providers `RustpipedClient`: `http_client` (one connection pool for
  every linked user), `try_new` with the address (http(s), no
  credentials in it) and a `RustpipedKey` (its `Debug` hides it; the
  header is built once and marked sensitive). Calls: `config`
  (`extensions`), `subscriptions`, `feed_page` (`FeedStart::Since` or
  `After(FeedCursor)`, limit clamped to `MAX_FEED_PAGE`), `live`,
  `video_detail(VideoId)`, and the playlist URLs `video_playlist`
  (`maxHeight`) and `twitch_live_playlist(TwitchLogin)`. Ids are
  percent-encoded as one path segment; empty and all-dot ids are
  refused. Answers are read up to 16 MiB.
- Types: `RemoteChannel`, `RemoteItem` (`RemoteItemKind` keeps unknown
  kinds), `LiveChannel`, `VideoDetail` with `RemoteChapter` and
  `RemoteSubtitle`, `RemoteService`. `wire_values` reads every field
  `null`-tolerantly (the guide promises `null` for unshipped parts) and
  maps -1 durations, counts and times to `None`, so one odd value never
  fails a feed page.
- `RustpipedError` by status, as the guide asks: 400 `BadRequest`, 401
  `Unauthorized`, 404 `NotFound`, 429 `RateLimited` (`Retry-After`, else
  a minute), 500 and the planned 403 `Unplayable`, 502
  `UpstreamFailed`, 503 `Unavailable`, carrying `message` and the
  planned `reason`; `Network` (with its causes), `InvalidAnswer` and
  `InvalidAddress` for the rest. `is_temporary` for retries: only
  429, 502, 503 and the network.
- Tests against a fake rustpiped (axum, mounted below a path): the key
  header, paging with the cursor, a Twitch item in the guide's shape
  with explicit nulls, unknown kinds and services, every error, path
  escapes, playlist URLs, the key and credentials kept out of text.

## P20.9b: linking rustpiped accounts

- Migration 0033: `libraries.owner_id` (a library one user owns; shared
  names stay unique, an owner's own names unique among theirs) and
  `rustpiped_accounts` (key, library, feed cursor, link and sync
  times). jf-db `RustpipedAccountRepository` (its `Debug` hides the
  key); `LibraryRepository::shared`, `owned_by`, `insert_owned`;
  `by_name` and renames look at shared libraries only.
- Owned libraries: `ContentRestrictions` adds the user's own libraries
  to their enabled folders and leaves every other owner's out of each
  user query (administrators with every folder included). They are
  never scanned or monitored, not listed by `/Library/VirtualFolders`,
  and deleting a user deletes their items in the same statement (left
  behind, the folder would show to everyone). jf-library
  `create_owned_library` / `delete_owned_library`; the Collections
  library's settings type is now `RowLibrarySettings`, shared by both.
- `/rs/Rustpiped/Settings` (administrators; `rustpiped.toml`) and
  `/rs/Users/{userId}/Rustpiped` (GET status, POST `{ApiKey}` checked
  with `/x/subscriptions`, DELETE unlinks and drops the library). One
  shared rustpiped HTTP client in `AppState`.
- Web client: Settings gains a Subscriptions tab (link, use another key,
  unlink; plain forms, cross-site posts refused) and the dashboard a
  Subscriptions page for the address.
- Queries made for no user (API keys, the public splashscreen) leave
  every owned library out. Unlinking deletes the items before the
  library row; a link reuses an owned TV-shows library an unfinished
  link left behind.
- Tests: the routes against a fake rustpiped (refused and failing keys,
  visibility to the owner alone, relinking keeps the library, unlinking,
  a deleted user's library gone), and the pages.

## P20.9c: syncing rustpiped subscriptions

- jf-api `SubscriptionItems` (pure): a linked user's YouTube channels
  as series, each year of videos a season, videos as episodes numbered
  by release within the year; stored items brought up to date (their
  creation dates kept; locked fields and non-sync pictures left alone),
  unsubscribed channels and empty seasons removed; folder values from
  children and keys as the scanner computes them. Paths
  `rustpiped://<owner>/youtube/...` make case-sensitive ids (unique per
  owner) and will give playback the video id; an episode's user data
  key is its path, so played state survives renumbering. Premieres and
  streams to come are unaired (virtual) episodes until their time.
  Shorts, members-only, live and Twitch items are not synced
  (per-library switches deferred: P20.9c2).
- `rustpiped_sync`: subscriptions (an empty list while series are
  stored syncs nothing), then the feed from the stored cursor (90 days
  on the first sync; a refused cursor falls back to an hour before the
  last sync; at most 50 pages a run; a failing page keeps the earlier
  ones), only new and changed rows saved, the owner's clients told, the
  position recorded unless the link was made again meanwhile. Pictures
  are downloaded into `<metadata>/rustpiped` during the sync (outside
  the swept cache; a failure is retried next time). One sync at a time
  (`AppState::rustpiped_sync_turn`); no server events for these
  private items.
- `ImageSource::Remote` (migration 0034) marks the sync's pictures.
- "Sync rustpiped subscriptions" task (`RustpipedSync`, every 15
  minutes; progress, cancellation; a refused key is logged, not a task
  failure), and a sync right after linking.
- Owned libraries' videos are left out of the trickplay, chapter
  picture and audio segment tasks (no files to read).
- Test against a fake rustpiped: two feed pages, filters, seasons and
  numbering, premieres past and to come, pictures served after
  rustpiped's address stopped working, played state kept through a
  renumbering, an unsubscribed channel removed.

## P20.6, P20.7 and P20.8: decided

- User decision 2026-12-11: P20.6 (CMAF and a DASH manifest) dropped,
  as every DASH-capable client also plays our fMP4 HLS; P20.7
  (`/rs/Sync`) postponed until a client of ours polls full lists;
  P20.8 (`docs/rs-openapi.json` from the `/rs/` route tables) to be
  built after P20.9.

## P20.9d: playing rustpiped videos

- jf-providers `HlsMaster`: a master playlist's variants (size,
  bandwidth, frame rate, codecs as Jellyfin names them, audio group)
  and audio renditions, addresses resolved; a media playlist is one
  variant. `RustpipedClient::without_key` and `master_playlist` (fetch,
  rustpiped's error mapping).
- jf-api `remote_playback`: a `rustpiped://.../youtube/video/<id>`
  episode's source is rustpiped's master playlist, read at play time
  and kept 5 minutes (`AppState::remote_playlists`). `PlaybackInfo`
  gives clients the master capped (`maxHeight`) to the tallest variant
  within their bitrate limit, as a remote HTTP `hls` source with that
  variant's video and audio as streams, so HLS clients direct play it;
  the transcoder (HLS, progressive, universal) reads one variant within
  the request's limits and the audio rendition as a second input,
  never the master (ffmpeg numbers a master's streams across all
  variants). The static stream route redirects (307) remote sources.
  rustpiped failures answer `NoCompatibleStream` (`RateLimitExceeded`
  on 429), the message logged.
- Test against the fake rustpiped: capped master and direct play,
  transcode for a profile without HLS, the redirect, an unplayable
  video. ffmpeg's reading of a video-only fMP4 variant plus an audio
  playlist checked by hand.

## P20.9e: rustpiped video detail

- jf-api `remote_detail`: opening a rustpiped episode (`GET
  /Items/{id}`) reads `/x/streams/youtube/{id}` with the owner's key
  (kept 30 minutes, `AppState::remote_details`), waiting 2 seconds at
  most and finishing in the background otherwise. The HTML description
  becomes the overview as text (unless locked); the chapters are saved
  with their picture addresses, which the chapter image route fetches
  through the remote image cache, and the chapter image refresh skips
  these items. The sync's short description now only fills an empty
  overview.
- Subtitles stay unstored: `remote_playback` appends them at play time
  as external `webvtt` streams (index 2 on) with rustpiped's address;
  the subtitle routes fetch such tracks (8 MiB at most). The transcoder
  gets none, so they cannot be burnt in.
- Test against the fake rustpiped: description, chapters and a chapter
  picture on opening, a subtitle track delivered through this server,
  the full description kept through a sync.

## P20.9f: live Twitch broadcasts

- Twitch channels become series (the series map keyed by service and
  id, as ids are unique per service). Each sync reads `/x/live`: a
  live Twitch broadcast is an episode (`rustpiped://<owner>/twitch/live
  /<channel>/<broadcast>`) dated its start, without run time; one that
  left the live list is removed, as rustpiped has nothing to play
  until its VODs ship (P20.9h).
- "Check rustpiped live broadcasts" (`RustpipedLive`, every 2 minutes):
  per user one `/x/live` request, a sync only when the broadcasts
  differ from the last sync's (`AppState::rustpiped_live_seen`). The
  sync task type serves both tasks (`SyncKind`).
- Playback of a live episode: the channel's current login from the
  owner's `/x/live`, then `/x/hls/twitch/{login}.m3u8` as an infinite
  remote source, not capped.
- Test against the fake rustpiped: an offline channel's empty series,
  the broadcast appearing, playing and disappearing.

## P20.8: the `/rs/` OpenAPI description

- `docs/rs-openapi.json` (OpenAPI 3.0.4) describes the 44 routes under
  `/rs/`: an `RsDoc` row per route beside its `ApiRoute` row (summary,
  access, query, body, answers; 400, 401 and 403 added from the access),
  tables in `RS_DOC_TABLES`. Schemas come from the body and answer
  types (`schemars` 1.2.3, MIT, new): requests under the deserialize
  contract, answers under the serialize one; doc comments become
  descriptions. `JfGuid` and `JfDateTime` describe themselves as uuid
  and date-time strings; the OIDC finish answer embeds Jellyfin's
  `AuthenticationResult`, described by reference to Jellyfin's spec.
- `cargo xtask rs-openapi [--check]` rewrites it through jf-api's
  `route_tables::rs_openapi_document_is_current` test, as
  `api-coverage` does; another test requires one row per `/rs/` route.

## P20.9g: watch state shared with rustpiped

- User decision 2026-12-11: wanted, so a long video started on one
  device resumes on another or in rustpiped's own players.
- jf-providers: `HistoryEntry`/`HistoryPage`; `RustpipedClient`
  `history_page`, `record_history`, `forget_history` (requests share
  one `send`).
- jf-api `rustpiped_history`: pushes after playback saves user data
  (progress every 30 s at most per video, stops always, starts never)
  and after marking played (the end) or unplayed (forget); pulls the
  history at each sync down to `history_pulled_at` (migration 0035)
  and its first page when the owner opens an episode. The newer side
  wins; 5 seconds of difference is the same position; past
  `MaxResumePct` the video counts as played.
- Test against the fake rustpiped's history: a synced position, a
  stop, marking played and unplayed, another device's newer position
  taken on opening.

## P20.9 follow-ups: users' own libraries kept to their owners

- `POST /Library/VirtualFolders/LibraryOptions` answers 404 for a
  user's own library (`LibraryRepository::get_shared`), as the folder
  list leaves it out.
- A collection whose items are all in other users' own libraries is
  hidden also from users with every folder and from API keys.
- Found on the way: routes answering an API key (no user) built their
  queries without restrictions, so `/Items` and others listed every
  user's Subscriptions items. `ContentRestrictions::for_viewer` now
  gives them `without_user` restrictions: no library scope (as
  Jellyfin), the users' own libraries hidden.
- Test: a collection of the owner's video seen by them alone, an API
  key listing none of their episodes, the options refused by id.- `progressive_transcodes::clients_that_stop_early` waits up to 5 s
  for the killed job's output to go (a fixed 500 ms failed under load).

## Secure cookies over HTTPS

- The web client's cookies carry `Secure` when the request came over
  HTTPS: jf-server's client origin middleware marks such requests
  (`jf_web::HttpsRequest`, from the scheme a trusted proxy forwards),
  and `caller::cookie_header`/`cookie_text` take the `Caller` (sign-in,
  Quick Connect, OpenID Connect, the theme version). The cookies the
  browser sets itself (settings, the music queue) go through
  `browser_cookie::set`, which adds `Secure` on an https page.
- Test: a sign-in forwarded as https by the socket proxy gets `Secure`
  cookies; plain HTTP or an untrusted client's header does not.

## P20.10: the missing Library operations

- User decision 2026-12-11: build them before real-client testing; the
  *arr update reports matter for the project's layout.
- jf-api `theme_media_routes` (ThemeSongs, ThemeVideos, ThemeMedia,
  inherited from parents), `library_routes` (CriticReviews, Counts,
  Ancestors, PhysicalPaths, MediaFolders), `library_options_info_routes`
  (AvailableOptions: our providers and Jellyfin's default image
  options), `library_update_routes` (Series/Movies Added and Updated,
  Media/Updated: a scan when something of ours matches),
  `item_delete_routes` with `item_deletion` (folder or file and
  sidecars, never outside or at a library folder).
- jf-db `ItemRepository::has_provider_id`, `descendants`,
  `ids_under_path`; jf-library `ScanCoordinator::is_scan_requested`.
- `item_list::item_or_root` (from the similar items route) gives API
  keys the no-user restrictions, so single-item lookups by key also
  leave users' own libraries out.
- Tests: the read-only routes, update reports with and without a match,
  deletion of a movie's own folder and of a file with its subtitles
  beside other media, refusals.

## P21.1: SyncPlay on the server

- User decisions 2026-12-11: SyncPlay is a major feature and must be
  sturdier than Jellyfin's; a member that stalls, lags or drops out
  catches up alone while the group plays on (ADR 0064), with Jellyfin's
  waiting for everyone as a setting; Jellyfin Desktop is wanted (P21.4).
- Research: Jellyfin's group waits without a limit while anyone
  buffers, pauses everyone on a join, mixes ticks and milliseconds in
  its recovery delay (`WaitingGroupState.cs`), uses one 500 ms tolerance
  for every link, sends to one socket per session and stamps queue
  snapshots with the last queue change. jellyfin-web's sync correction
  is off by default, so the server's timed commands do all the syncing.
- New L1 crate `jf-sync-play` (no I/O): `PlayQueue` (Jellyfin's queue
  rules), `Group` (members, the four states, request handling, catch-up
  with a learned lead per member, misses, on-its-own time, disconnect
  grace), `SyncPlayGroups` (sessions to groups), 23 tests including
  scenario tests of the catch-up.
- jf-api: `SyncPlayHub` (the groups behind a lock, a 250 ms timer that
  rests without groups), `sync_play_message` (the wire messages),
  `sync_play_access` (the permissions, queue visibility and lengths),
  `sync_play_routes`, `sync_play_request_routes`, `/rs/SyncPlay/Settings`
  (`syncplay.toml`), `SessionSockets::send_all`; sessions' sockets
  opening and their sessions ending reach the groups.
- Tests: a group through the router (join, a queue erin may not see,
  ready, a common start, leave), permissions, the settings.

## P21.2: SyncPlay over real sockets

- jf-server test `sync_play`: two users on real WebSockets against a
  listening server form a group on a scanned movie, start together, a
  member reporting from behind is sent ahead alone and started when the
  group gets there (the other hears nothing), a second page of a device
  hears the group, and a member whose sockets close and reopen is told
  the paused position without the group hearing it left.
- The syncplayv2 conformance kit was read and not run: it tests that
  project's protocol v2 extension, and two scenarios expect the group to
  pause for a stalled member (ADR 0064). jf-server gained chrono as a
  dev-dependency.

## P21.3: SyncPlay in the web client

- User decisions 2026-12-11: lyrics are wanted, last (Phase 22); older
  Twitch broadcasts come in for the same recent window as YouTube
  (P20.9h).
- jf-web core without a browser: `UtcTime` (the API's stamps without a
  date library), `ClockSync` (`GetUtcTime`, the shortest round trip of
  eight), `GroupMessage` (the socket's SyncPlay messages),
  `SyncPlayFollower` (commands to player steps as jellyfin-web obeys
  them, reports, `SpeedCorrection`).
- `/web/syncplay` (list, create, join, leave; plain forms) and "Watch
  together" on videos, seasons and series (`POST
  /web/item/{id}/together`), with a group cookie; the `SyncPlayBar`
  island in the shell on every page while in a group (socket, clock,
  join, notices); `sync_play_link` between it and the player;
  `GroupFollow` in the player (timed steps, reports from media events,
  speed correction); a group icon; the SyncPlay strings of jellyfin-web
  and two of our own.
- Server (jf-sync-play): a join from a member already in the group
  restores it quietly; a slightly late catch-up starts at the group's
  position; groups with nobody connected are not listed.
- Checked in two headless Chromium browsers on a scratch server: a
  first catch-up left bea 310 to 420 ms behind, which led to the speed
  correction and the late-start fix; then the two stay within 20 ms
  through pauses, a seek from the other member, and a leave.
- Tests: follower, clock and message units; jf-sync-play scenarios
  (quiet re-join, late start, unlisted groups); jf-server page tests.

## P21.6: Listening together

- User decision 2026-12-11: SyncPlay for music, separate from video's
  "Watch together", built before P21.4.
- "Listen together" on albums, songs and artists (`POST
  /web/item/{id}/together` builds their tracks as the queue); the music
  player is in the shell while in a group.
- `MusicGroup`: the group's queue mirrored into the bar (tracks looked up
  through `Items?Ids=`, `TrackItem` shared with Instant Mix), the
  video player's `GroupFollow` on the playing `<audio>` element, which
  preloads fully in a group so `canplay` brings the ready report.
- `sync_play_link`: a music side (queue updates, a new entry without a
  player, leaving); the bar's requests for the queue (set, remove, move,
  shuffle, repeat, new queue, queue next or last, previous).
- The follower starts an entry on every move to it (repeat one).
- Checked in two headless browsers on a scratch server with a three-track
  album: joined within 60 ms and correcting, then within 10 ms after a
  skip, a pause and resume, and a track's end. The video check still
  passes.

## rustpiped's OpenAPI document

- The user passed on rustpiped's OpenAPI document (2026-12-11); kept as
  `spec/rustpiped-openapi-2026-12-11.json`, listed in AGENTS.md and
  P20.9h.
- Checked against our client: nullable channel names, feed item titles
  and live entry names and titles are read as empty instead of failing
  the page; history entries name their video by `url` (or `id`).
- rustpiped's answers (2026-12-12): history entries carry `id` from
  that day (`url` before); a YouTube channel's name is null until its
  first fetch. Series and episodes without a name show a stand-in
  (`display_name`, `display_title`) until the next sync brings one.

## P21.4: SyncPlay in Jellyfin Desktop

- Read the app's `PlayerComponent.cpp` (2026-12-12) for mpv's bridge:
  paused loads, position updates every 100 ms of movement, exact seeks
  with no completion signal, a `buffering` signal.
- `GroupMedia`: `GroupFollow` drives an element or mpv (`NativeVideo`
  in the player, `NativeMusic` in the music bar). With mpv, ready is
  the target reached, the `paused` signal after a load, or a 2 s
  timeout. The speed set is remembered, not read back.
- mpv loads a group's entry paused (`autoplay: false`); `buffering` is
  heard; the music bar follows a group through mpv too; the SyncPlay
  pill stays visible over mpv's picture.
- Tested with a fake `window.api.player` (behaving as the source) beside
  a browser on a scratch server: 20 to 60 ms apart for video and music,
  through pauses, seeks, track changes and leaving. Not tried in the
  real app.


## P21.5a: Guest links, the server

- The user chose a guest token on the existing routes behind one gate
  over separate guest endpoints (2026-12-12, ADR 0066).
- `jf_sync_play::GuestLinks` inside `SyncPlayGroups`: links (random
  code, watch-only or control, most guests, expiry) and passes (guest
  token, name, own device). A pass ends with its link, when its guest
  leaves or is dropped, or after 2 minutes unused. A link ends with its
  group, at expiry, or when revoked.
- `RequestAuth` resolves guest tokens before the database: the
  creator's access, the guest's own device and name,
  `AuthorizationInfo.is_guest`. Guest sessions have no user. Guest
  sockets cannot start the session, task or activity listeners.
  Members are named "{name} (guest)".
- `guest_gate`, a route layer of the API router, keeps a table of what
  guests may reach: queue items (item, `Ids` lists, playback info,
  streams, HLS, subtitles, attachments, trickplay, segments), pictures
  of those items and their albums, seasons and series, the group's
  SyncPlay (controls only for control links, never queue changes), time
  sync, public info. Everything else answers 403. A test checks the
  table against the routes.
- `/rs/SyncPlay/GuestLinks`: make (10 guests and 24 hours by default,
  at most 7 days), list, revoke (the creator or an administrator), and,
  anonymously, look at a link and come in under a name.
- Tests: the link store, guests in groups (jf-sync-play), and a guest
  over a real socket (jf-server `guest_links`).

## P21.5b: Guest links, the web client

- The SyncPlay page of a browser in a group lists its guest links
  (address from the request's host, watch-only or control, guests, time
  left, "End link") and makes new ones (control, most guests, hours).
- Guest pages (`guest_page`): the link's page (the group's name and a
  name to enter, or why the link cannot be used), the group's page, a
  video's player page, leaving, and a farewell. They use `GuestShell`
  (the shell's slots without libraries or user menu) and
  `ShellData::guest`, which asks the API for nothing. Cookies: the
  guest's token and device, the group, and `jf_guest`. Other pages send
  a guest back to its group's page; signing in drops the mark.
- The SyncPlay bar knows a guest (`SyncPlayTarget.guest`): videos open on
  guest pages, Leave posts to the guest route, and the group's end leads
  to the farewell. Players skip playback reports for guests; music
  lookups leave out an empty `UserId`.
- Fixed on the way: a music bar hydrating after the group's first entry
  was handed out never started it. `sync_play_link` now keeps the last
  queue and lets the music bar claim a pending track.
- Checked in two headless browsers on a scratch server. A guest followed
  a film within 10-30 ms; its watch-only pause was refused while the
  group played on; revoking sent it to the farewell. On a control link
  it followed an album within 40 ms and its skip moved everyone. The
  members' video and music checks still pass.

## P21.5c: Security review of guest tokens

Every way a guest token could reach the server was reviewed: the gate,
token resolution, the socket, the web pages, and each handler the gate
lets guests reach. All requests go through the API router (the web pages
call it in process). The gate and `RequestAuth` read the token the same
way. Sessions and socket messages give guests no user. Fixed:
- `/Items?Ids=q,q&Ids=q,q` passed the gate, but the handler read no ids
  and listed the creator's library. The gate now reads `Ids` with the
  handler's parser and refuses an empty list.
- Trickplay's `mediaSourceId` named any item. The gate now requires a
  `mediaSourceId` to be one of the path item's own sources, on every
  item route.
- A guest of an administrator's link could act for any user (`UserId`).
  Guests now get the creator's access without `IsAdministrator`.
- `DELETE /Videos/ActiveEncodings` now only stops the guest's own
  device's encodings.
- The legacy HLS routes (file names whatever the item) and
  `/Users/{userId}/Items/{itemId}` are no longer open to guests.
- Guest names with control or direction-override characters are
  refused.
The guest test now tries each of these.

## Security review of the whole server

Four read-only reviews covered authentication, per-route authorization,
files, processes and outbound requests, and the web client. Every finding
was checked against the code (and Jellyfin's source) before fixing:
- Remote access off and the remote IP filter were stored but never
  enforced. `jf_api::remote_access` now answers 503 to outside addresses
  they turn away, on every path.
- Permission policies (Download, CollectionManagement, LiveTv*,
  SubtitleManagement, LyricManagement) skipped the default checks. A user
  without remote access, or outside their schedule, passed them. They now
  take the default handler's refusals as Jellyfin does, but not its
  blanket pass for administrators: an administrator still needs the
  permission (stricter than Jellyfin, user decision).
- Web forms only refused `Sec-Fetch-Site: cross-site`, so a sibling
  subdomain could post them with the user's cookie. `jf_web::page_guard`
  now requires `same-origin`, for login and logout too. Pages also get
  `X-Frame-Options`, `frame-ancestors`, `Referrer-Policy` and `nosniff`.
- Anonymous image requests could ask for any size, and one large size
  exhausted memory. Outputs are now bounded at 8K UHD's pixel count, or
  the original's if that is more.
- A playlist named `..` made its deletion remove the data folder.
  Playlist folder names of dots are replaced, and deletion refuses `..`.
- An NFO's `<thumb>` naming a non-image file got that file sent by the
  anonymous image route when decoding failed. Unprocessed originals are
  now sent only with an image extension.
- Attachments of type HTML, SVG or script were served as such. They are
  now sent as bytes, sandboxed and not sniffed.
- Playlists can be deleted only by their owner or an administrator, as
  in Jellyfin.
- The login throttle counts checks in progress, so parallel guesses
  wait. IPv6 addresses count by /64.
- Guest-link addresses use the host a trusted proxy forwarded
  (`jf_web::ClientHost`).
- A guest pass now waits 10 minutes for its guest to join (was 2).

## Tightening what Jellyfin leaves open

The user asked to tighten every item the whole-server review left at
Jellyfin's level. Each is stricter than Jellyfin with the same API:
- Remote control (play, playstate, commands, messages, browse) needs
  the caller to be in the target session, `EnableSharedDeviceControl`
  for a session without a user, or `EnableRemoteControlOfOtherUsers`
  for another user's, on a device they may use
  (`remote_control::check_control`; administrators and API keys any).
- `POST /Sessions/{id}/User/{userId}` is for administrators; removing
  an added user is for administrators, the session's user or the added
  user.
- `DELETE /Videos/ActiveEncodings` names the caller's own device unless
  an administrator calls; a play session's jobs are stopped only from
  the device they were started for (jf-media `kill_jobs`, `HlsJobs`).
- `GET /System/Configuration` is for administrators. Named
  configurations other than `branding` and `encoding` too; users get
  `encoding` without its paths and devices (jellyfin-web's video player
  reads it for the fallback font).
- `ScheduledTasksInfoStart` is ignored from sockets of non-administrators.
- `POST /Sessions/Viewing` names only a session the caller is in, and
  only an item they may see.
- `GET /Playlists/{id}` leaves out entries the caller may not see.
- `ResetPassword` needs the current password as a change does, and logs
  the user's other devices out.
- A session ending (logout, revoked token or device, password change,
  disabled or deleted user) closes its sockets; a revoked API key closes
  the sockets it opened.

## Hardening: a per-user stream limit

The first of the lower-priority hardening items from the security
review. One user could start any number of transcodes. Now
`/rs/Streaming/Settings` (`streaming.toml`, dashboard Playback, Stream
limits) caps one user's concurrent server-made streams, default 5 (user
decision), 0 for none. Jobs carry their user (`EncodingRequest`,
`JobIdentity`, `HlsJobKey`); `jf_api::stream_limit` counts ffmpeg jobs
and native HLS playbacks by play session and refuses a new one (429),
and `PlaybackInfo` answers `RateLimitExceeded` when the server would
have to make the stream. A stop report now also closes the play
session's native HLS playback, which otherwise lingered 5 minutes.

## Hardening: bounded downloads

Remote image downloads read the whole answer, and remote subtitle
tracks checked only the announced length before reading everything. A
server could fill memory with a chunked answer. `jf_providers::BodyLimit`
reads in chunks and stops past its limit (images 32 MiB, subtitle tracks
8 MiB); the rustpiped client uses it too.

## Hardening: a Content-Security-Policy

Pages answer with a full policy: `default-src 'self'`, scripts and
styles from the server or carrying the page's nonce, `wasm-unsafe-eval`
for the islands, `object-src 'none'`, `base-uri 'self'`. The nonce
(`jf_web::page_nonce`, Leptos's `nonce` feature on the server only) is
an HMAC of the rendered page under a key made at start, so a page keeps
its `ETag`. `navigation.js` copies it onto swapped pages' hydration
scripts. Checked in headless Chromium: pages, islands, page swaps and
playback without violations.

## Hardening: the offline page cache and the sign-in page

The service worker kept up to 30 pages, each holding the token its
islands call the server with, until an explicit sign-out. It now
empties the page cache whenever the sign-in page opens, which is also
where a revoked or expired token lands.

## Hardening: a budget for the image cache

Processed images are cached under names made from the request, so many
sizes of one picture could fill the disk. `jf_images::CacheBudget`
keeps `resized-images` within 4 GiB: past it, the least recently used
files go, down to three quarters (a file read is marked used at most
daily; the file just written always stays).

## Hardening: a ceiling for guest links

A link with `MaxGuests` 0 let in any number of guests. Every link now
admits at most 50 at once (`MAX_GUESTS_PER_LINK`); 0 means 50, and a
larger number is refused.

## Fix: the in-page player's size and controls

After leaving the theatre view or full screen, the in-page player's
controls sat at the top of the picture: with the top bar hidden, the
bottom bar was the overlay's only child and its spacing put it first.
It is now pinned to the bottom. The in-page frame also keeps one size
(16:9, at most 78% of the window's height) with the picture fitted
inside, instead of taking the media's shape.

## Fix: guest links made in place and copied

Making or revoking a guest link posted a full page load. The SyncPlay
bar came back with no memory of the group's entry and opened the item
to play it, so the user landed back on the media. Both forms are now
sent in place (`data-in-place`), keeping the bar and the docked player.
Each link has a Copy button, and a new link is copied at once
(`data-copy-new`, navigation.js). The copy uses the Clipboard API, or a
selected text field when the page is plain http.

## Videos outside season folders are skipped

A series whose episodes sat loose in its folder showed them in counts
and Next Up, but under no season, so the series page could not list
them. Jellyfin makes virtual seasons for such files. The user chose
instead to skip them (2026-12-13): Sonarr always uses season folders, so
these files were put there by hand. The series resolver now takes
episodes only from season folders, at any depth. Videos elsewhere in a
series folder are counted and logged as a warning per series, naming
the fix (a `Season NN` folder).

## Queueing in a SyncPlay group from cards, item pages and selections

Videos could only replace a group's queue ("Watch together"); only
music could be added. Cards outside the home rows had no menu at all.
Every poster and wide card now has a "⋯" button opening one shared menu
(`item_menu`), which navigation.js points at the card's item. It offers
"Play next" and "Add to play queue" inside a group, "Watch together"
outside one, and the played and favourite marks. Item pages in a group
get a menu with the two queue actions, and the selection bar gets them
for several items. All post to `/web/items/queue`. Series and seasons go
in as their episodes. A group with nothing playing starts the items, as
jellyfin-web plays what is queued when nothing plays.

## Next episodes are offered, not started

The next episode started on its own: "play next episode automatically"
was on (Jellyfin's default), and the "Up next" card only showed for
episodes of ten minutes or more, so short ones gave no warning. In a
SyncPlay group, the end of an entry always moved the queue on. Now the
setting is off for new users (migration 0036; existing users keep
theirs). The card shows near the end of any episode with a next one (a
quarter of a short episode, at most 30 s). Without the setting the card
asks ("Next Episode", "Start now") and stays after the end. In a group
the setting decides whether a member's player moves the queue on. The
card does not show in a group, where the queue, not the series, decides
what comes next.

## Fix: transcode when the browser cannot play a direct stream

The player ignored the media element's errors. A file the browser could
not decode (here an MP4 whose index points past its end: Firefox
refuses it, Chromium plays up to the gap) froze on its last frame. Each
attempt also logged decode warnings and kept the tab's loading
indicator going. On `MediaError` 2 to 4 the player now asks
`PlaybackInfo` again with direct play and direct stream off and goes on
from the same position, as jellyfin-web retries. A failed transcode
shows the playback error. The plan is now known before the element gets
its source, so an early error finds it. Checked in Firefox with a
truncated MP4.

## Fix: GPU transcodes into padded frames

Lowering the bitrate in the player stalled the stream: libplacebo
logged "Validation failed: dst->params.blit_dst" with a backtrace for
every frame. `pl_render_image` clears the target outside its crop, and
encoder frames are padded (640x360 coded as 640x368), but our render
targets lacked `TRANSFER_DST`. The failure is only logged and the render
returns success, so the GPU tests never saw it. Render targets now take
transfers. jf-placebo-sys counts the errors libplacebo logs
(`error_count`, exposed as `PlaceboStage::logged_errors`), and the render
and encode test helpers assert none were logged. With the fix reverted,
the encode tests fail.

## Fix: translation markup and the add-library form

Two reports from trying the test build. jellyfin-web's translations carry
a little markup ("click <b>Finish</b>") that jellyfin-web inserts as HTML.
We showed it as text on the wizard's last step and in the Base URL help.
`RichText` shows bold, italic, code and line breaks and keeps any other
tag as text, so a translation cannot add elements to a page. It is used
for the wizard's closing text and for the help lines of config forms and
access lists.

Adding a library without pressing Enter after typing its name posted an
empty name and got a bare 400. The folder browser's links were built
from the page's address, so browsing dropped what had been typed (Enter
only worked because it put the name into the address). On the add form
(dashboard and wizard) each folder is now a submit button of the form
itself (`browse=`), keeping the name and type. A blank name takes the
folder's name ("/mnt/Anime" gives "Anime"); only a missing folder is
refused.

## Player quality menu

The user asked to force a lower bitrate even when a file plays directly.
The video player's OSD has a Quality menu (next to Speed) with "Auto" and
jellyfin-web's bitrates. A choice is saved as jellyfin-web's
`setMaxStreamingBitrate` saves it: the `maxbitrate-Video-{in network}`
and `enableautobitratebitrate-…` local storage keys that Settings →
Playback edits, for the network `GET /System/Endpoint` reports. The
stream is then asked for again from the current position, so a limit
below the source's bitrate transcodes. The player keeps the limit each
stream was asked with (`Player::limit`) to check the menu entry. Checked
in Chromium: 1.5 Mbps switched from direct play to HLS and back at the
same position.

## Fix: sessions going offline and online while browsing

The activity log filled with "is online" / "has disconnected" pairs a few
seconds apart while a tab stayed open. Our client opened the server's
WebSocket only on the home page (to refresh itself) and closed it on any
other page, and a session ends with its last socket. Now every signed-in
page carries the socket address on `<body data-socket>`, which page swaps
keep, so one socket lasts the visit; a closed socket is reopened (1 s,
doubling to a minute). The home page's refresh-on-change is a separate
marker (`data-live-refresh`). On the server a session now ends 10 s after
its last socket closes, and only if none opened again (`SessionSockets`
grace, `end_if_unused`). A full page load (saving a settings form, a
reload) then counts as the same visit. Jellyfin ends the session at once;
its client rarely reloads. Test fixtures that close sockets use no grace.
A new test reconnects within the grace and checks the session's end once
it passes. In Chromium, four page changes and a reload kept one session,
and one "disconnected" came 10 s after the browser closed.

## Fix: "Skip Intro" over a whole episode

The user's anime release uses Matroska ordered chapters: "OP", "Main" and
"ED" all start at 0:00 (the opening and ending live in other files), then
two "Next ep. preview" chapters. A segment runs to the next chapter that
starts later, so the "OP" chapter became an intro until the preview at
20:40, and the button stayed for the whole episode. Only start times are
kept (as Jellyfin's `ChapterInfo`, and as ffprobe lists these chapters),
so a chapter starting where another starts now gives no segment. An
opening or recap longer than a quarter of the run time is dropped too.
Segments come from chapters on each request, so no rescan is needed.
ADR 0031 has the rules.

## Fix: learning the speed of an encode that ends quickly

`transcode_manager::a_finished_encode_teaches_its_speed` failed twice
under the full test run. The stderr reader and the exit watcher of an
ffmpeg job were separate tasks. The watcher read the speed sample as soon
as the process exited, possibly before the reader had parsed the final
progress lines, and for a short encode those can be the only ones past
the 10 s sample threshold. The watcher now waits for the reader to reach
the end of stderr (at most 2 s) before learning the speed.

## Fix: the wizard's Next drops a library filled in

On the wizard's library step "Next" was a link, so a name and folder
filled in but not added with "OK" were lost. Next is now a submit button
of the add form (`next=1`). A library filled in is added (a blank name
takes the folder's), then the wizard goes on. A hint under the form says
what OK and Next do, and that libraries can be added later; the step
already lists the libraries added so far.

## Library scan progress on the home page

A new server's home page stayed empty while its first scan ran. For
administrators the home page now starts with a card per library whose
refresh is active (`RefreshStatus`/`RefreshProgress` of `GET
/Library/VirtualFolders`), each with a progress bar (`LibraryScans`).
navigation.js moves the bars with the `RefreshProgress` messages the
server sends administrators' sessions, and refreshes the live page when
a library without a card reports progress (a scan starting) or a scan
ends. Other users see no card, as they get no progress messages
(Jellyfin sends them to administrators only). Adding a library already
starts a scan (`refreshLibrary=true`). Checked in Chromium while adding
a library of 400 files.

## Fix: pages that never finish loading in Firefox

A page with the theme inlined (no `jf_theme` cookie) prefetched the
stylesheet with `<link rel="prefetch">`, whose response set the cookie.
In a user's Firefox that prefetch never finished, so the page stayed
`interactive` and the tab kept spinning. And when the cookie was gone but
the service worker had the stylesheet cached, the worker answered the
prefetch without the cookie, so every page stayed inlined and prefetched
again. The inlined `<style>` now names the stylesheet (`data-theme`);
navigation.js fetches it after the page's load and sets the cookie
itself. Checked in Firefox: with the cookie deleted before each load,
the next load restores it and every load completes.

## SyncPlay room

A user found the SyncPlay flow awkward: the group's video filled the
window, and the group's queue and guest links were on another page. A
member now watches in a room, `/web/syncplay/room/{id}`, where "Watch
together" leads and where the bar opens each new entry. The player stays
in the page at a theatre size (fullscreen still works; mpv in a desktop
app still fills the window). Beside it, the group: name, Leave, the
members live, and the guest links. Below it, the queue: each entry
looked up once, with its picture, title and length, and buttons to play,
move up or down, or remove it, plus shuffle and repeat
(`SyncPlayRoom`, an island fed by the bar through `sync_play_link`).
Guest link forms there carry `back` and `data-part`: navigation.js sends
them and replaces only `#room-links`, so the video plays on. The bar's
pill shows in the room only for its notices; narrow windows stack
player, queue and group. ADR 0065 amended. Checked in Chromium with two
members (one joining from the SyncPlay page lands in the room, both
players in step), moving, removing and a guest link made in place.

## Sessions show their transcode (stats for nerds, server side)

Sessions never carried `TranscodingInfo`, so no client (the dashboard's
activity, jellyfin-web's playback info, our coming stats overlay) could
say what a transcode makes. Jellyfin writes it into the session at every
ffmpeg progress line; here jf-api's `TranscodeSummaries` records, per
device, what each request a transcode serves makes (HLS segments of any
backend, progressive streams), and `GET /Sessions` builds the session's
`TranscodingInfo` from it while the session plays by transcode: codecs,
direct flags, container, size, channels, reasons, and the live frame
rate, bit rate and completion of the device's running ffmpeg, else the
target bit rate and the last segment's position. Native GPU encodes
leave `HardwareAccelerationType` out (no Vulkan in the enum). Tested end
to end with real ffmpeg (`hls_transcodes`).

## Playback Info in the player (stats for nerds)

A user asked for "stats for nerds". The video player's Quality menu now
ends with "Playback Info", which opens an overlay over the video, as
jellyfin-web's playerstats: the play method (direct playing, remuxing,
direct streaming, transcoding) and player; what the browser shows
(resolution, dropped and corrupted frames from
`getVideoPlaybackQuality`, seconds buffered ahead); while transcoding,
the session's `TranscodingInfo` (codecs with "direct" for copies,
channels, bit rate, progress, frame rate against the source's,
the encoder, each reason in jellyfin-web's words); and the original
media (container, size, bit rates, codec and profile, range type,
audio channels and rate). It refreshes every second and asks
`/Sessions?deviceId=` only while the stream is a transcode. The
playback answer's sources and streams now carry the fields it reads.
Checked in Chromium on a direct play and on a native GPU transcode
forced by the quality menu.

## The SyncPlay room for guests

Guests let in by a link watched on a bare player page. Their item page
(`/web/guest/item/{id}`) is now the room too: the player at a theatre
size, the group's name, members and Leave (to the guest farewell)
beside it, and the queue below, to read only (`RoomTarget.editable`;
the server lets a guest play, pause and seek at most). Checked in
Chromium: a guest joining through a link lands in the room with the
member's queue and both names listed.

## UX pass from a tour of every page

The user asked for a look over the pages for clear UX improvements. A
browser tour of every page (desktop and a 390 px phone) found, and this
fixes: cards without artwork were empty dark boxes (now the item kind's
icon, in poster and wide cards); the video player was a black box
before play when an item had no backdrop (the poster now falls back to
a wide picture, else the primary image); albums put "Listen together"
before Play (Play comes first, as on video pages); "1 items" (our own
singular); the user list's avatar letters sat in a corner; on a phone
the playback and subtitle settings, dashboard libraries, user and
activity pages scrolled sideways (`minmax(0, 1fr)` columns, selects
and paths held to the width, wide tables scrolling by themselves) and
the letter bar took three lines (one scrolling row now).

## P20.9h, part A: rustpiped's item flags

- jf-providers: `feed_items` (the batch lookup `/x/feed/items`, at most
  100 keys, `RemoteItemKey`), `twitch_vods` (a channel's saved
  broadcasts, paged), `twitch_vod_playlist`, `RemoteItem::picture`
  (the best of Twitch's fixed sizes), `LiveChannel` thumbnails; the
  "planned" notes on shipped fields updated. Tested against the fake.
- The sync rechecks the YouTube episodes of the last 14 days (newest
  first, at most 500) through the lookup, as the feed sends each item
  once and rustpiped learns flags later: age-restricted videos are
  rated `18` (parental ratings are now assigned in the sync), a
  members-only one leaves the library, a video found not restricted
  loses that rating. A lookup failure keeps them as they are.
- `PlaybackInfo` answers `NotAllowed` when rustpiped refuses a video
  for its age restriction, a membership, privacy or the country.
- Part B (channel banner and description) was already taken in P20.9c.

## P20.9h, part C: saved Twitch broadcasts

- A saved broadcast is an episode keyed by its VOD id, dated by its
  start, with its length, Twitch's 1280-wide picture and an end date
  (`expiresAt`), after which the sync removes it; it plays rustpiped's
  VOD playlist (`twitch_vod_of`; `maxHeight` only on YouTube's).
- Ended live episodes are looked up through `/x/feed/items` with the
  recheck: a saved one becomes its VOD's episode, an unsaved, missing
  or unanswered one leaves, one rustpiped still holds as live waits for
  a later sync.
- A Twitch channel's saved broadcasts of the last 90 days are read once
  (`TwitchVod::to_remote_item`, at most 10 pages of 30), on its first
  sync or the next one for channels synced before; the series'
  `DateLastRefreshed` marks it. A list that fails is read again next
  time; an unknown channel is not.
- Live episodes show Twitch's preview, not kept on disk (its address
  changes every few minutes).
- Tests against the fake: a broadcast going live, ending unsettled,
  saved (its VOD playing), and ending unsaved; a new channel bringing
  its recent VOD and not the expired or older ones, read once.
- docs/pitfalls.md: backup tests need 5 GB free in the temporary
  folder (they failed on a nearly full tmpfs).

## P20.9h, part D: YouTube live

- A YouTube stream is the episode of its video, from the feed's `live`
  item or, when the feed has not sent it yet, from `/x/live`'s entry
  (`itemId`). Dated by its start, without a run time while live.
- Playback reads a YouTube episode without a run time as live: an
  endless source. Its playlist is cached apart from the recording's.
- The flag recheck of recent episodes turns it into the recording when
  the stream ends (run time, title), under the same id.
- Tested against the fake: a stream only in the live list playing
  endless, then its recording with a run time. P20.9h, and with it
  P20.9, is done.

## P22a: lyrics streams on scan

- Phase 22 split into a-e in PLAN.md. Jellyfin 10.11 has no lyrics
  provider of its own (plugins add them).
- jf-naming `ExternalKind::Lyric` (`.lrc`, `.elrc`, `.txt`). Tracks look
  for lyrics files as videos look for sidecars (`Sidecars::find_lyrics`);
  the first is the track's `Lyric` stream, numbered after the file's
  own, as `AudioFileProber.AddExternalLyrics` does.
- A track without one has the lyrics of its tags written to `<name>.lrc`
  in its metadata folder on its probe (never the media folder, whatever
  `SaveLyricsWithMedia` says: ADR 0023; not for locked tracks or extras),
  recorded among its sidecar files so the next scan sees no change. The
  ATL track is now read once per probe and shared with the tag reading.
- `AudioData::has_lyrics`, read with the item from its stored streams (no
  stored flag to keep in step); `HasLyrics` on every track's DTO.
- Migration 0037: tracks probed before are probed once more on the next
  scan, to find their lyrics.
- Test clip `lyrics.flac` (LRC lyrics in its `LYRICS` comment; ffmpeg's
  MP3 muxer writes `lyrics` as a TXXX frame, not USLT). Tests: tag
  lyrics saved once and not reprobed, a lyrics file preferred (nothing
  written), `has_lyrics` following the stored streams.

## P22b: reading lyrics

- jf-core `Lyrics` (`lyrics.rs`, `lrc_lyrics.rs`): Jellyfin's
  `LrcLyricParser` over LrcParser 2025.623.0 (start times anywhere in a
  line, several meaning one line each, stable sort by time, `<m:ss.xx>`
  word tags read into time tags only for lines with one start time, cues
  per non-blank part in UTF-16 positions, the last ending at the next
  line), falling back to `TxtLyricParser` (every line trimmed, untimed).
  LrcParser's rules were read from its source (karaoke-dev/LrcParser,
  default branch; the tag itself not checked).
- `GET /Audio/{itemId}/Lyrics` (`jf_api::lyrics_routes`): the first lyrics
  stream whose file parses; a file gone since the scan is skipped (404,
  where Jellyfin answers 500).
- Tests: parser cases (sorting, repeats, metadata lines, word cues,
  UTF-16 positions, fallbacks); the route with synced lyrics and cues,
  plain lyrics without `Start`, 404s, `HasLyrics` on tracks only.

## P22c: lyrics upload and delete

- `POST`/`DELETE /Audio/{itemId}/Lyrics` (`jf_api::lyrics_routes`,
  `LyricManagement`). An upload parses as its file name's extension and
  is saved as `<track stem>.<extension>` in the track's metadata folder
  (`save_lyrics`, for P22d's downloads too); the track's other lyrics
  files are deleted (metadata folder) or hidden (elsewhere), ADR 0023.
- The stored lyrics stream changes at once, without probing the track
  again (the one-item media refresh would apply its tags again with
  default options).
- A deleted lyrics file stays hidden; the scan does not write the tags'
  lyrics to a hidden path (Jellyfin's refresh would bring them back).
- Tests: permission, replacement of a media-folder file, the stored
  stream, delete, the 400 cases; a scan not rewriting deleted lyrics.

## P22d1: LRCLIB lyrics, opt-in

- User decision 2026-12-14: LRCLIB built in, opt-in per music library
  (ADR 0067; ADR 0060's ban on remote metadata providers does not cover
  lyrics).
- jf-providers `LrcLibClient`: `/api/get`, `/api/search`, `/api/get/{id}`;
  one request at a time 200 ms apart, a 429 retried once after
  `Retry-After`; the user agent names this server. Behaviour taken from
  the official plugin's source (jellyfin-plugin-lrclib, master) and
  LRCLIB's API docs.
- jf-api `lrclib_lyrics`: search (all artists joined, album, synced
  results first; only for libraries that enabled LRCLIB), preview and
  download (saved as uploads are) behind the three remote lyrics routes;
  Jellyfin's provider id and remote id format.
- Library options: `DisabledLyricFetchers` lists `LrcLib Lyrics` by
  default (jf-core `LRCLIB_LYRICS`), migration 0038 adds it to stored
  lists, `/Libraries/AvailableOptions` offers it with `DefaultEnabled:
  false`. jf-web's library page has the "Lyric downloaders" box
  (`FieldKind::Unticked`: a `Disabled...` list as ticked choices).
- Tests: against a fake LRCLIB (off by default, search order, ids,
  metadata, preview, download, 404s), the migration, the form field.

## P22d2: Download missing lyrics

- jf-api `LyricScheduledTask` (Jellyfin's type name, key
  `DownloadLyrics`, daily interval): each track without a lyrics stream
  in a library that enabled LRCLIB, looked up by exact match
  (`lrclib_lyrics::download_exact`: the plugin's strict search, title,
  first artist, album and length) and saved, synced lyrics first.
- Not as Jellyfin does it: misses (and 4xx refusals, such as lengths
  over an hour) go to the new `lyrics_misses` table (migration 0039,
  jf-db `LyricsMissRepository`) and are left for 30 days; tracks whose
  lyrics were deleted (a hidden lyrics sidecar) are skipped; a network
  failure ends the run instead of timing out on every track.
- jf-api depends on jf-naming now (`extensions::is_lyric`).
- Test against the fake LRCLIB: which tracks are asked, synced and
  plain saves, and a second run asking nothing.

## P22e: lyrics in jf-web's Now Playing view

- jf-web `music_lyrics`: the current track's lyrics, asked for
  (`GET Audio/{id}/Lyrics`) while the Now Playing view is open, once
  per track and not for tracks whose `HasLyrics` is false (queue entries
  carry it now; queues kept before stay unknown and ask). A "Lyrics"
  chip beside shuffle and repeat, shown for tracks that have some,
  puts the lyrics panel where the queue is. Synced lyrics (jellyfin-web's
  rule: the first line has a start) mark the playing line, keep it in
  the middle, and seek on click; plain lyrics are text. Lines are plain
  DOM written once per track, with one click listener (as the queue).
- Checked in Chromium on a scratch server: the line followed playback
  and a seek, and the chip hid for the next track, which has none.

## P23.1a: HEVC and AV1 encoding settings, master playlist extras

- `AllowHevcEncoding` and `AllowAv1Encoding` (encoding.toml) reach
  `AppState::encoder_options`; before, both were always off whatever the
  administrator chose, so transcodes never picked HEVC or AV1.
- jf-media `ExtraVariant::for_job`: the master playlist entries after
  the main one, which waited on the transcoder since P11.4 — SDR
  fallbacks of copied HDR video (AV1/HEVC when allowed and copied, then
  H.264) and the two lower adaptive bit rates for remote clients that
  ask. jf-api `variant_url::extra_variant_url` amends each URL's own
  query keys (Jellyfin shares one query between entries). `HlsCall`
  carries the client's address for the local network check.
- jf-web's transcoding page gains jellyfin-web's "Encoding format
  options" (the two checkboxes); four string keys added.
- Tests: the entries in jf-media's master playlist tests, the URL
  amendments, and a route test where allowing HEVC turns a transcode
  from H.264 to HEVC.

## P23.1b: the item filters that had data

- jf-db `VideoFilters` on `ItemQuery`: `isHd`/`is4K` with Jellyfin's
  widths (1200, 3800, height 2100), `minWidth`/`maxWidth`/`minHeight`/
  `maxHeight` on the stored file size, `hasSubtitles` from the stored
  streams, `videoTypes` (every video a `VideoFile`), `is3D` and
  `isPlaceHolder` (never true here). Read by `ItemsRequest`.
- `adjacentTo` on `/Items`: the item and its neighbours in sort order,
  paged afterwards (`items_routes::page_in_memory`, shared with playlist
  order); the TV episodes route's helper is reused.
- docs/wire-format.md: the "accepted but not applied" list now holds
  only the live TV flags (`collapseBoxSetItems` was done before).

## P23.1c1: settings that were stored and never read

- `AllowEmbeddedSubtitles`: a probe leaves out the file's own text,
  picture or all subtitle streams as the library says (after sidecar
  numbering, so indexes stay); full scans and the one-item refresh after
  a subtitle upload both follow it. `MediaStream::is_text_format` and
  `is_text_subtitle` moved to jf-core for the scanner (jf-media's
  helpers call them).
- `ChapterImageResolution`: chapter pictures fit within the setting's
  box, keeping their shape and never enlarged (Jellyfin stretches with
  `-s`).
- `ResponseTimeMiddleware` (jf-api `response_time`): `X-Response-Time-ms`
  on every answer, and the slow response debug log under
  `EnableSlowResponseWarning`/`SlowResponseThresholdMs`.
- `DisabledLocalMetadataReaders` stays unread: Jellyfin never reads it.
- P23.1c split: the embedded video metadata Jellyfin reads with the
  `EnableEmbedded*` options (`FetchEmbeddedInfo`) is P23.1c2.

## P23.1c2: embedded video metadata

- jf-library `metadata::apply_video_tags` (`video_tag_merge`), after
  each video probe: the probe's `EmbeddedMetadata` fills empty, unlocked
  fields as Jellyfin's `FetchEmbeddedInfo`/`FetchPeople` do. The scan
  reads NFOs before probing, so tags only fill; the title
  (`EnableEmbeddedTitles`, `EnableEmbeddedExtrasTitles`) and MP4 episode
  numbers (`EnableEmbeddedEpisodeInfos`) apply only to videos without an
  NFO. The one-item refresh after a subtitle change keeps them off,
  since it does not know about the NFO.
- jf-web's library page offers the three switches and
  `AllowEmbeddedSubtitles` for movie and show libraries (jellyfin-web's
  strings).

## P23.2: books and photos dropped (ADR 0068)

- jf-import leaves `Book`, `AudioBook`, `Photo` and `PhotoAlbum` items
  out with a note per kind; a left-out photo album's place in links
  goes to its parent (Jellyfin keeps home videos in albums), as a
  library media folder's goes to its library (`item_rows::stand_ins`).
- jf-web's add form (dashboard and wizard) offers no books libraries
  and labels home video libraries "Videos" (`HeaderVideos`); a books
  library made elsewhere shows a note that it stays empty
  (`RsBooksNotKept`).
- Tests: book and photo queries answer empty lists (`/Items` by type
  and media type, resume rows); the importer leaves them out.

## P23.3a: music video libraries scanned

- `resolve::resolve_music_videos`: the movie resolver's own-folder and
  mixed-folder rules with Jellyfin's `parseName` false, so a music
  video is named after its file (even in its own folder) and no year is
  taken from the name; path provider ids, NFOs (`movie.nfo` or
  `<name>.nfo`, any root element) and extras as for movies.
- `movie_items` builds `MusicVideo` items (image rules of other videos)
  for music video libraries. Artists link by name in DTOs and become
  artist items through the by-name refresh, as before; the embedded
  tags of P23.1c2 fill a music video's album and artists.

## P23.3b: home video libraries scanned

- `resolve::resolve_home_videos` and `build::home_video_items`: every
  video file a `Video` named after its file (no year parsed, its
  `<stem>.nfo` read, images as a video in a mixed folder), every folder
  with a video somewhere below it a `Folder` (folder artwork), each the
  child of its folder or the library. Folders holding only photos are
  left out (ADR 0068); extras folders, extras and samples are skipped
  as Jellyfin's resolver skips them.
- Tests: the build (nesting, ancestors, what is left out) and a stored
  scan that an unchanged rescan does not rewrite.

## P23.3c: mixed movies and shows libraries scanned

- `resolve::resolve_mixed_series`: a folder below the media folder is a
  series when it holds `tvshow.nfo` or a season folder (Jellyfin's
  `SeriesResolver` without a collection type), at any depth outside
  other series; the rest of the tree resolves as a movies library
  (`FolderTree::without` the series). Jellyfin's check of loose
  episode files there looks at the folder's path, not the file's, so it
  never matches; ours has none either.
- A library without a type resolves as a mixed one (Jellyfin stores
  "mixed" as no type); a content type override without a resolver here
  still leaves its folders empty.

## P23.4a: automatic collections

- A movie's collection name (NFO `<set>`) is stored in the item's data
  as Jellyfin's `TmdbCollectionName` (`Item::collection_name`,
  `set_collection_name`); the importer keeps Jellyfin's.
- Collection creation and adding moved from jf-api's routes into
  jf-library (`create_collection`, `add_to_collection`) so scans can
  use them.
- `scan::gather_collections` runs after scans, before collections take
  their items' values: movies of libraries with
  `AutomaticallyAddToCollection`, grouped by name, go into the box set
  of that name, or a new one for two or more (`CollectionPostScanTask`).
- jf-web's library page offers the option for movie libraries.
- docs/wire-format.md: the rating update on adding was already done;
  the note saying otherwise is corrected.

## P23.4b: client auto-discovery

- jf-api `auto_discovery`: `run_auto_discovery` binds UDP
  `0.0.0.0:7359` when `AutoDiscovery` is on at startup and answers
  "who is JellyfinServer?" with Jellyfin's `ServerDiscoveryInfo` JSON
  (field order and null `EndpointAddress` kept); `serve_discovery`
  takes the socket, so the test uses its own port.
- `AddressSelector::smart_api_url_for(IpAddr)` (`GetSmartApiUrl(IPAddress)`),
  which the request form now calls.
- jf-server runs it as the supervised task `auto-discovery`.

## P23.4c: folder images from their children

- `build::primary_from_children`, after the children values in each
  scan (and `primary_from_children_of` in the importer, so a first scan
  changes nothing): plain folders and albums without a primary image
  take the first local primary below them (files first, then sort
  name; albums from tracks only), as Jellyfin's folder image providers.
  The folder points at the child's file (new `ImageSource::Child`,
  migration 0040) instead of a copy; scans drop and choose it again,
  and an admin's delete hides it.

## P23.4e: a frame as a video's primary image

- jf-api `frame_image_refresh`: the picture queue gives a video without
  a primary image the frame a tenth of the way in (Jellyfin's
  `VideoImageProvider`), taken with the chapter picture sampler (ADR
  0062) at the video's size, stored as `frame.jpg` in its metadata
  folder with the source `Embedded`. Gated by the library's type options
  ("Screen Grabber", now offered by `/Libraries/AvailableOptions` and on
  by default for new libraries); skipped for placeholders, shortcuts,
  remote videos and hidden frames.
- P23.4d (collages) is held for the user with a proposed reshape.

## P23.4f: playlist files

- `resolve::playlist_files` and `build::playlist_file_items`: `.m3u` and
  `.m3u8` files in music and mixed libraries become audio `Playlist`
  items (folders, as in Jellyfin) under the nearest folder, artist or
  album item.
- `scan::link_playlist_files`, after scans and before the collection
  pass: reads each file, resolves relative entries, keeps existing
  files inside typed libraries (`PlaylistItemsProvider`), maps them to
  items (`ItemRepository::media_ids_at_paths`) and sets the playlist's
  linked children; gives it open access with no owner.

## P23.4d: collection, playlist and genre images

- User decisions 2026-12-15: P23.3d dropped (jf-web's folder view
  already serves music video, home video and mixed libraries); P23.4d
  reshaped to Jellyfin's collection picture and playlist and genre
  collages, without library tiles (no text rendering).
- jf-images `square_collage` (`BuildSquareCollage`: 2x2, column by
  column, wrapping, stretched cells, PNG).
- jf-library `scan::refresh_dynamic_images` after scans and
  `refresh_dynamic_image` for one item: locked collections point at
  their first member's picture (`ImageSource::Child`); playlists,
  genres and music genres get a collage in their metadata folder
  (`ImageSource::Collage`, migration 0041) named after a hash of its
  pictures, so it is redrawn only when they change; old files are
  deleted. jf-api `folder_image_refresh::queue` runs it in the
  background after playlist and collection edits.

## P23.5a1: the metadata editor's fields

- jf-web `metadata_editor_page` at `/web/item/{id}/edit` (and an edit
  button among the item page's actions), for administrators: the item
  as `GET /Items/{id}` answers it, kept as JSON so that fields the page
  does not show go back unchanged, posted whole to `POST /Items/{id}`.
  Which fields show and their labels follow jellyfin-web's
  `metadataEditor` per item type; ratings, languages, countries and
  external ids come from `GET /Items/{id}/MetadataEditor`. Lists are
  edited one entry per line; locked fields are the unticked boxes.
  Not offered: air days and times, the 3D format, TV channel fields;
  people follow in P23.5a2.
- jf-web `config_form` gains field kinds for the editor: a paragraph,
  lines (strings or `{"Name"}` objects, keeping the stored object of a
  name), optional numbers and decimals (empty is null) and dates (a day
  input that keeps the stored time when the day is unchanged).

## P23.5a2: the metadata editor's people

- jf-web `people_editor`: in the metadata editor (not for people,
  genres, studios and channels), a row per credit with its name, kind,
  role and a box removing it, and an empty row adding one; saved with
  the other fields in `People`, in their order. No reordering, as in
  jellyfin-web; the role shows for every kind, where jellyfin-web
  shows it for actors and guest stars only.

## P23.5b: the image editor

- jf-web `image_editor_page` at `/web/item/{id}/images` (linked from
  the metadata editor), for administrators: the item's images and
  backdrops with previews and sizes, deleting each (with a
  confirmation), moving backdrops left and right, and uploading an
  image of a chosen type. The browser posts a multipart form; the page
  sends the file to `POST /Items/{id}/Images/{type}` as base64, as
  jellyfin-web does (`ApiClient::post_text`). Uploads are limited to
  22 MB, so the base64 stays within the API's 30 MB body limit.
  No remote image search: the server has no image providers, and
  jellyfin-web hides the search then too.
- jf-web enables axum's `multipart` feature (adds the multer crate)
  and uses base64.

## P23.5c: the subtitle editor

- jf-web `subtitle_editor_page` at `/web/item/{id}/subtitles` (linked
  from the metadata editor for videos), for administrators and users
  managing subtitles (jellyfin-web's `canEditSubtitles`): the video's
  subtitle tracks; deleting an external one for administrators (the
  API needs elevation); uploading one with its language, forced and
  hearing impaired marks for users with `EnableSubtitleManagement`
  (the API needs it, administrators included). The file's extension
  is the format, from jellyfin-web's list (sub, srt, vtt, ass, ssa,
  mks). No search: the server has no subtitle providers.
- jf-web `edit_outcome`: the image and subtitle editors' redirect back,
  with `?failed=1` when the API refused a change. `ShellData` carries
  `manages_subtitles`.

## P23.5d: the lyrics editor

- jf-web `lyrics_editor_page` at `/web/item/{id}/lyrics` (linked from
  the metadata editor for audio), for administrators as jellyfin-web's
  `canEditLyrics`: the track's lyrics with their times, deleting them,
  uploading a `.lrc` or `.txt` file, and searching the providers
  (LRCLIB where the library enabled it, ADR 0067) with a preview in a
  `<details>` box and a button downloading each result.
- Changes need `EnableLyricManagement`, which the user DTO never
  reports (Jellyfin's `GetUserDto` leaves it false), so the forms show
  to every administrator, as in jellyfin-web; a change the API forbids
  comes back as `?failed=forbidden` (`edit_outcome`) and the page says
  the permission is needed.

## P23.5e1: "Add to playlist" and "Add to collection"

- jf-web `playlist_add_page` (`/web/add/playlist?id=...`, ids repeated
  as a selection posts them): the user's playlists they may edit
  (`GET /Playlists/{id}/Users/{userId}`, `CanEdit`, asked at once for
  all) or a new one, named and public or not; then the playlist's page.
  As in Jellyfin 10.11, an item already in a playlist is not added
  again.
- jf-web `collection_add_page` (`/web/add/collection?id=...`), for
  administrators and users managing collections (`ShellData` carries
  `manages_collections`): a collection or a new one, locked as
  jellyfin-web makes them by default, without its "search for
  metadata" box (no metadata providers, ADR 0060).
- `user_data_change::selected_ids` reads the `id` list of a selection
  form or query. The pages have no link yet: P23.5f's item menu and
  selection bar add them.

## P23.5e2: playlist entries and collection removal

- Playlists open on a details page (`item_link::has_details_page`), as
  in jellyfin-web, with jf-web `list_entries`: the entries in order,
  and for users who may edit the playlist (`CanEdit`) buttons moving
  each up or down and removing it (`/web/list/{id}/move`,
  `/web/list/{id}/remove`).
- A collection's page has a folded "Remove from collection" list for
  users managing collections.
- The collection pages are for users with `EnableCollectionManagement`
  only, administrators included (P23.5e1 let administrators in): the
  API asks everyone for it, and the user DTO reports it.

## P23.5e3: the music queue into a playlist

- The music player's now-playing view has an "Add to playlist" chip (as
  jellyfin-web's queue page has a "Save" button opening its playlist
  editor): a link to `/web/add/playlist` with the queue's track ids
  (at most 1000, a selection's limit), hidden while the queue is
  empty.

## P23.R1: the name Foxden

- ADR 0069: the project is called Foxden (the user's Sonarr rewrite is
  Denkeeper); Jellyfin's wire names stay, and nothing looks for the
  old names.
- The program is `foxden` (a `[[bin]]` name in jf-server; `foxden
  import`), its default data folder `$XDG_DATA_HOME/foxden`, our
  environment variables `FOXDEN_BIND`, `FOXDEN_DATABASE_*`,
  `FOXDEN_SOURCE_URL`, `FOXDEN_REQUIRE_GPU` and `FOXDEN_ASS_DUMP`.
- The web client names itself "Foxden Web" and shows "Foxden"; user
  agents, the Vulkan application name, the encoder speeds header and
  the rustpiped task keys (`Foxden.Rustpiped.*`) follow; the docs say
  Foxden.

## P23.R2: the crates are foxden-*

- Every crate `jf-*` is now `foxden-*` (`foxden-core`, `foxden_api`,
  `#[foxden_test_database::test]`), with the layer check, scripts,
  docs and the web bundle (`foxden_web.js`, `foxden_web_bg.wasm`).
- Our cookies and browser storage keys (`foxden_token`,
  `foxden_language`, `foxden-music`, ...) and the test databases
  (`foxden_test_*`) follow; nothing reads the old ones (ADR 0069).
  foxden-test-database's stale-template sweep matches the new prefix
  (its `LIKE 'foxden\_test\_%'`; with the old pattern every process
  missed the new template and raced to build it).
- Kept: the Jellyfin wire types `JfGuid` and `JfDateTime` (modules
  `jf_guid`, `jf_date_time`) and the dev container names in
  docs/dev-environment.md.

## P23.R3: /rs/ becomes /foxden/

- Our own routes moved from `/rs/` to `/foxden/` (the Jellyfin API is
  untouched), with the web client, the example plugin and the docs.
- The names that said "rs" followed: `FoxdenDoc`,
  `FOXDEN_ROUTE_TABLES`, `FOXDEN_DOC_TABLES`, the `foxden_openapi`
  modules, `cargo xtask foxden-openapi` writing
  `docs/foxden-openapi.json`, and the web client's own string keys
  (`Foxden*`, formerly `Rs*`).

## P23.R4: the Ember theme

- jf-web's theme is "Ember": fox orange `#f2762e` and amber `#f6a33b`
  on warm near-black, cream text, and `--on-accent` (dark) for text
  and marks on filled orange, as white reaches only 2.8:1 there. The
  cool literals (purple tints, blue-grey surfaces and greys) became
  warm ones; library and genre tile palettes became earth tones.
- `assets/favicon.svg` is a placeholder fox mask (favicon and logo).
- `scripts/gen-web-strings.py` turns "Jellyfin" in jellyfin-web's
  strings into "Foxden" (9 kept keys, every language).
- docs/branding.md: names, the palette with contrast ratios, and the
  images to design.
- Checked on a running server with headless Chromium (wizard, home,
  library, item and dashboard pages).
- Follow-up: the danger button keeps white text (5.4:1 on its red;
  the dark button text reached only 3.5:1 there).

## P23.5f1: the item page's menu

- An item's page has a "⋯" menu (`MoreMenu`, `ItemMoreMenu`) with
  jellyfin-web's `itemContextMenu` entries and conditions: add to
  collection (collection managers) or playlist, download and copy
  stream URL (`CanDownload`), delete (`CanDelete`, labelled by type),
  edit images and lyrics and refresh metadata (administrators), edit
  subtitles (administrators and subtitle managers, who had no link
  before). The music player's "Play next"/"Add to play queue" and the
  SyncPlay group's queue entries moved into it, so a page has one "⋯".
- `/web/delete?id=...&next=...` confirms (jellyfin-web's texts; a
  series counts its episodes), lists the items the user may delete and
  leaves out the rest, deletes them one at a time and returns to `next`,
  or to the first item's season, series or parent when `next` was a
  deleted item's page. The API refuses with a 401, which the page shows
  as a failed delete, not a lost sign-in.
- `/web/refresh?id=...&next=...` is jellyfin-web's refresh dialog as a
  page (administrators): the three modes, replace images and trickplay
  images, sent as the dialog sends them.
- `/web/item/{id}/download` sends the browser on to
  `/Items/{id}/Download?api_key=...`, keeping the token out of pages;
  "Copy stream URL" copies that address (`data-copy-url`, made absolute
  by the page script).

## Test fix: query_counts counts only the request's statements

- foxden-api's `query_counts` test counted every `sqlx::query` event on
  its thread, background tasks' included (the picture queue and image
  refreshes of the items it adds), so its counts depended on timing and
  it failed about two runs in three. It now counts only statements
  inside a span around the request, and fails if it counts none.

## P23.5f2: the cards' menu and the selection bar

- The cards' shared "⋯" menu adds jellyfin-web's card entries: add to
  collection (collection managers) or playlist, download, delete and
  refresh metadata (administrators), each a GET form or link the page
  script points at the card's item. A card's button says what its item
  offers (`data-menu-collection`, `-playlist`, `-download`, `-delete`,
  `-refresh`), and the script shows only the entries whose
  `data-menu-need` it names (the video entries use it too).
- The library's selection bar adds "Add to collection", "Add to
  playlist", "Delete" (users who may delete somewhere: `ShellData`
  `deletes_content`) and "Refresh metadata", GET buttons opening those
  pages with the selected ids (`formmethod`).
- The card listings ask for `CanDelete` and `CanDownload`; the shell
  provides `MenuRights` as context.
- Checked in headless Chromium on a preview server: the card menu's
  entries per item, the selection bar, the item page's menu, and the
  delete and refresh pages; the card's Delete and the selection's Add
  to playlist open their pages with the right ids and `next`.

## P23.5g1: the Profile settings tab

- `/web/settings/profile`, the first settings tab (jellyfin-web's
  "Profile"): the user's image (upload, delete; `POST`/`DELETE
  /UserImage`) and, for users signing in with a password, the password
  form (the current one when they have one, the new one twice). A wrong
  current password (403) or a refused image says so on the page.
- The top bar's avatar shows the user's image when they have one
  (`ShellData::image_tag`), else their initial.

## P23.5g2: the forgot password pages

- The sign-in page links "Forgot Password": `/web/login/forgot-password`
  sends the user name to `POST /Users/ForgotPassword` and shows its
  answer as jellyfin-web's alerts do (ask an administrator, try again
  at home, or the PIN file written on the server, with a link on);
  `/web/login/forgot-password/pin` redeems the PIN and lists the users
  whose password is now the PIN, or says the PIN was wrong (a wrong or
  throttled PIN alike).

## P23.6: trickplay on the seek bar, picture-in-picture

- The item page gives the player the trickplay resolutions of the item's
  own media source (`PlaybackTarget.trickplay`, `trickplay::TrickplaySheet`).
  Over the seek bar, the moment under the pointer shows in a bubble:
  its thumbnail (jellyfin-web's choice: the widest sheet at most a fifth
  of the display width, else the narrowest; the same tile arithmetic),
  its chapter's name and its time. The bubble is kept over the bar at
  either end.
- A picture-in-picture button by fullscreen, where the browser has the
  API (not Firefox, which offers its own) and the video plays in the
  page rather than a desktop app's mpv; called through `Reflect`, as
  web-sys keeps PiP among its unstable APIs.

## P23.7a: foxden-web as a controllable session

- A user's pages (`<body data-remote>`, not a guest's) report
  capabilities whenever their WebSocket opens: audio and video, media
  control, no persistent identifier (as jellyfin-web), and the commands
  followed here (navigation, messages, volume, audio and subtitle
  streams, repeat and shuffle; not fullscreen, which browsers refuse
  without a gesture, nor the TV layout's key commands).
- `navigation.js` takes the messages, also from the SyncPlay bar's
  socket: it opens the home, settings, search and item pages, shows
  `DisplayMessage`, and passes player commands to the playing video,
  else the music player (`remote_command::RemoteCommand`, parsed in
  Rust). A `Play` of a video opens its page to play at the position
  asked (`data-autoplay` now carries seconds); tracks go to the music
  player, which plays or queues them (`PlayNow`, `PlayNext`,
  `PlayLast`; the group's queue in SyncPlay), loading the page again
  with the music player first when there is none.
- Checked in headless Chromium against a preview server, driven from
  another session over the API.


## Fix: what real media found
A test server with real releases (MKV, h264 with AAC, FLAC or E-AC3,
fansub ASS with a dozen attached fonts, SRT) turned up three faults
the generated test media did not:
- Font attachments answered 404 on a video's first play: the player
  asks for every font at once, each request ran the folder's whole
  extraction, and the runs clashed on the same `.partial` files.
  Extractions of a folder now take turns (`foxden_api::KeyGates`, the
  subtitle cache's per-source gate made generic and shared with it);
  burn-in takes the same turn.
- The web client drew ASS text 12% too large in fonts like Roboto: the
  canvas measures hhea's ascent and descent, libass the OS/2 Windows
  ones. `ass_fonts` now reads each carried font's extent (`LineExtent`,
  `extent_for`) and the canvas sizes carried fonts from it; checked
  against libass frames of the same file, the lines now match to the
  pixel.
- Signing in with an empty name showed the bare error page (the API's
  400): the sign-in form now says the name or password is wrong.

## P23.7b1: the dashboard's session cards
P23.7b is split in three (dashboard cards, the "play on" choice, the
remote control panel). The dashboard's devices are now jellyfin-web's
`DeviceCard` (`foxden_web::session_card`): the device, app and user,
what plays (artist, series or album over the item's name, or the name
over its year), position and running time, a bar with the transcode's
progress behind the played part, and how it plays
(`DisplayPlayMethod`, `getDisplayPlayMethod`'s rules) in a disclosure
with jellyfin-web's explanation and, for a transcode, what it makes and
why. A session that takes remote control (a socket open and media
control reported, as in Jellyfin) gets play/pause and stop while it
plays, and a message form (shown for 5 seconds): plain forms posting to
`/web/dashboard/sessions/{id}/playstate` and `/message`, which pass them
to `/Sessions/{id}/Playing/{command}` and `/Sessions/{id}/Message`. No
logo images or live refresh: the page shows the state when it loads.

## P23.8a: user data cleanup
The user chose P23.8's gaps (PLAN.md: thirteen sub-steps; `/metrics`,
`metadata/People` images, the Upcoming tab, local trailers and the
controls settings dropped) and dropped P23.7b2 and P23.7b3 for now.
User data is keyed by the item's user data key, so it outlives removed
items and comes back with a re-added one; it never went away. Migration
0042 adds triggers on `items`: a delete (statement-level, so a cascade
costs one update per statement) or a changed key dates the data of keys
no item uses any more (`retention_date`, which Jellyfin's import already
fills). `CleanupUserDataTask` (`UserDataRepository::prune_detached`)
deletes data dated over 90 days ago whose key is still unused, so data
an item took back in the meantime stays. Jellyfin gives the task no
trigger; ours runs daily, as the data otherwise stays for good.

## P23.8b: the Folders view
With `EnableFolderView` on, `/UserViews` lists a "Folders" view (in the
server's language) for every user, with Jellyfin's id
(`GetNamedView(name, folders, "")`: the hash of
`<metadata>/views/folders_namedview_<name>`) and collection type
`folders` (`foxden_api::folders_view`). Jellyfin stores it; here it is
made on request like the playlists view: `item_list::visible_item_or_view`
answers it, and `item_list::parent` reads it as the user root folder,
so its children are the libraries the user may see and its descendants
everything in them. The setting gets its page in P23.8l (library
display); until then it is set through `/System/Configuration`.

## P23.8c: the audio normalization scan
`AudioNormalizationTask` (Jellyfin's "Audio Normalization", daily)
measures the integrated loudness (EBU R128) of the tracks and albums
of libraries with `EnableLUFSScan`; DTOs give `NormalizationGain` as
-18 less it, else the track's ReplayGain tag. Jellyfin runs ffmpeg's
`ebur128` filter per track and again over each album joined; here
ffmpeg only decodes to raw float samples and `foxden_media::Loudness`
(the `ebur128` crate, MIT, histogram mode) measures in-process, so each
file is decoded once and an album's value comes from its tracks' gating
blocks gated together. Our native demuxers read only Matroska and MP4,
so ffmpeg still decodes. As in Jellyfin an album needs two tracks, and
a track with a tag gain or a value is skipped. Values moved from
`audio_items.lufs` to `item_loudness` (migration 0043), which item
saves never write (the task and the importer do, the importer after
every item is in, and now for albums too), so rescans keep them;
triggers drop a track's value when its file changes and an album's when
one of its tracks changes, joins or leaves (Jellyfin never measures
again). Found on the way: the `REPLAYGAIN_TRACK_GAIN` tag was read but
never stored; probing now stores it and unchanged tracks keep it.

## P23.8d: the library filter dialog
Library pages get jellyfin-web's filter dialog as a disclosure under
the toolbar (`foxden_web::filter_panel`): a GET form of check boxes for
the choices the tab offers (`library_filters::offers`, after
`setVisibility`: played status, series status for shows, features for
movies and shows, video types for movies) and the genres, parental
ratings, tags and years `/Items/Filters` lists for the tab, keeping a
chosen value it no longer lists. The address carries them as repeated
`f=`, `genres=`, `ratings=`, `tags=` and `years=` (`LibraryFilters`,
read from the raw query since axum's `Query` keeps one value a name)
and they become jellyfin-web's `/Items` parameters (`Filters`,
`SeriesStatus`, `Has...`, `VideoTypes`, `IsHD`/`Is4K`/`Is3D`, `Genres`,
`OfficialRatings`, `Tags`, `Years`). The single played-status select
went into the panel; older `filter=` addresses still work. Checked on
the real library: choosing a genre narrows the shows and keeps the
address.

## P23.8e: the Suggestions and Episodes tabs
Movie, show and music libraries get jellyfin-web's Suggestions tab
(`foxden_web::library_suggestions`), second as there, rows loaded in
parallel with its queries: Continue Watching, Recently Added Movies and
the `/Movies/Recommendations` categories ("Because you watched ...",
scoped to the library); Continue Watching, Recently Added Episodes and
Next Up; Recently Added Music, Recently Played and Frequently Played.
Empty rows are left out; the tab has no sort form, letters or pager.
Show libraries get the Episodes tab: episodes as wide cards with their
series' name, jellyfin-web's nine sorts (by series name first) and the
filter panel, which now offers episodes the specials (`ParentIndexNumber=0`)
and unaired choices, features and video types. jellyfin-web's "missing
episodes" choice is left out: a scan makes no missing episodes. Checked
on the real anime library.

## P23.8f: the Networks, Artists and Playlists tabs
Show libraries get jellyfin-web's Networks tab: the studios of their
shows (`/Studios`) as tiles (`GenreTile` became `NameTile`) that open
the Shows tab narrowed to the studio (`studio=`, `StudioIds`). Music
libraries now have jellyfin-web's tabs in its order: Albums,
Suggestions, Favorites, Album Artists (`tab=albumartists`), Artists
(`/Artists`, every artist of albums or songs; the cards open the
artist) and Playlists (the user's audio playlists, `MediaTypes=Audio`,
since playlists live outside the libraries), Songs, Genres. The artist
tabs no longer send `IncludeItemTypes=MusicArtist`, which artist lists
read as the kind of the items whose artists count, so the album artists
tab listed nothing. Playlist cards without a picture are square. The
letter, genre, artist and studio a page is narrowed to travel through
its forms as one list (`LibraryQuery::narrowing_fields`). Checked on
the real anime library and a generated music library: an artist tag
"A; B" stays one artist, as in Jellyfin while the library's
`UseCustomTagDelimiters` is off (its default).

## P23.8g: media info and scenes
Item pages get jellyfin-web's Scenes row (`foxden_web::scene_row`,
after the people): the chapters with pictures (only when the first has
one, as `renderScenes`), each with its name and start time; a card
reloads the page's player starting at its chapter (`data-autoplay` now
carries a position from links too). The "⋯" menu gets "Media Info" for
items with media sources, a page of its own
(`/web/item/{id}/mediainfo`, `media_info_page`) listing what
jellyfin-web's `itemMediaInfo` dialog does: each version's container,
path (administrators only) and size, then its streams in `sortTracks`
order without data streams, with each type's facts (codec, profile,
level, resolution, frame rate, layout, bit rate, Dolby Vision fields,
colour, default/forced/external, ...); sizes as `getReadableSize`
writes them. Checked on the real anime library after the chapter
picture task: a scene card starts playback at its chapter.

## P23.8h: theme songs and videos
jellyfin-web's theme media, opt-in as there: the display settings get
its "Theme songs" and "Theme videos" toggles (`enableThemeSongs`,
`enableThemeVideos`, off by default), kept with the user's display
preferences rather than in the browser, so the server asks for theme
media (`/Items/{id}/ThemeMedia?InheritFromParent=true&SortBy=Random`)
only for users who want it (`foxden_web::theme_media`). Item pages
other than libraries, people, channels and programmes carry a marker
naming the owner and the streams (videos before songs, as
`themeMediaPlayer`). The page script plays songs on one `<audio>`
outside the page, kept while pages of the same owner follow (a series,
its seasons and episodes), and a video behind the hero (muted when the
browser refuses sound); nothing starts while other media plays, and
other media starting stops it. Checked in a browser on a generated show
with `theme.mp3` and `backdrops/opening.mp4`.
Also: foxden-api's `query_counts` test counted no statements once more
in the full checks; `count_queries` now rebuilds tracing's callsite
interest cache after setting its subscriber (a stale "never" interest
is the likely cause), with `tracing-core` (already in the lockfile, MIT)
added as a dev-dependency for it (docs/pitfalls.md).

## P23.8i: the screensaver

jellyfin-web's screensavers in foxden-web. The display settings page
gains its three fields (screensaver: none, backdrop or logo, none by
default; idle time, 180 seconds; backdrop interval, 5 seconds), kept in
the browser under jellyfin-web's own per-user keys
(`{user id}-screensaver` and so on) by the `LocalSettings` island,
which now handles number inputs too. The app shell names the user on
`main#content` (`data-user`) so the page script can read those keys.
`navigation.js` checks every 5 seconds, as jellyfin-web's manager does:
past the idle time since the last input or video stop, with no video
playing (theme videos aside), it shows the backdrop screensaver (random
backdrops of movies, shows and artists from jellyfin-web's own Items
query, cross-faded with their names) or the logo one (ours drifting on
black, still for reduced motion); any input hides it. Checked in a
browser on a preview server.

## P23.8j1: the display and home settings

jellyfin-web's remaining display and home settings that our pages act
on. `foxden_web::DisplayChoices` reads them under jellyfin-web's keys
and defaults: the library page size (`libraryPageSize`, 100; 0 shows
everything, `LibraryQuery::with_page_size`), the item page banner
(`detailsBanner`; off drops the hero's backdrop), Next Up's age limit
and rewatching (`maxDaysForNextUp`, `enableRewatchingInNextUp`, sent as
`NextUpDateCutoff` and `EnableRewatching` by the home page) and episode
pictures in the home page's wide rows
(`useEpisodeImagesInNextUpAndResume`; episodes only, other items keep
their wide picture). jellyfin-web keeps most of these in the browser; we
keep them with the display preferences, as the server renders the pages
they change. The display page also sets `DisplayMissingEpisodes`. The
home settings page adds "hide watched content from Recently Added"
(`HidePlayedInLatest`) and the libraries in the user's order
(`OrderedViews`), each with "display on home screen" (`MyMediaExcludes`)
and "display in home screen sections" (`LatestItemsExcludes`); the
`SectionOrder` island now reorders every `.section-order` list. Checked
in a browser on a preview server.

PLAN splits P23.8j (P23.8j2 keeps the playback and subtitle settings,
listing those left out) and gains P23.8o, a missing episode warning
before the player goes on (user request 2026-12-16).
PLAN also gains P23.8p, a parametric equalizer with AutoEQ import
(user request 2026-12-16).

## Build: less debug info, and query_counts' missed statements

Debug builds keep file and line tables for our own crates and no debug
info for dependencies (`[profile.dev]`): each test program linked to
several GB before, and the debug build's writes stalled the machine's
disk. foxden-api's `query_counts` test counted no statements once more:
while only one dispatcher is registered, tracing-core computes a new
callsite's interest from the registering thread's default subscriber
alone, so a sqlx callsite first reached by another test's thread during
a counted request was cached as "never"; `count_queries` now keeps a
second, do-nothing dispatcher registered for the run (and drops the
interest cache rebuild and the `tracing-core` dev-dependency tried
before). P23.8p's profiles are now kept per user on the server (user
request 2026-12-16).

## P23.8j2a: audio normalization, channel and width limits

The playback settings page gains jellyfin-web's audio fields, kept in
the browser under its keys: the allowed audio channels
(`{user id}-allowedAudioChannels`, "Auto" by default) and audio
normalization (`{user id}-selectAudioNormalization`: track gain by
default, album gain, off), and under the video quality the largest
transcoding resolution (`maxVideoWidth`: "Auto", the screen's longer
side, or 360p to 8K) and whether it limits direct play too
(`limitSupportedVideoResolution`). `ProfileLimits` carries them into
both players' device profiles as jellyfin-web's `browserDeviceProfile`
and `apphost` do: the channel count on every transcoding profile and
as `AudioChannels` conditions on audio and video audio, the width as a
condition on the video transcoding profile and, when asked, on video
played directly. The music player's `MusicGain` applies each track's
`NormalizationGain` (or its album's, asked for as jellyfin-web asks)
through a Web Audio gain node behind each deck element, routed only
once the audio context runs; queue entries now carry the gain and the
album. DTS and TrueHD are left out (browsers decode neither), so are
Chromecast, external players and cinema mode.

Checked on a preview server against a real, unmanaged FLAC collection
(1,057 tracks, 34 albums): names, album artists and years from tags,
Japanese titles intact; the loudness scan (11 minutes) gave -11 dB for
loud modern masters to +6 dB for a 1956 jazz album, and playing it
applied x1.765 (track gain), x1.998 (album gain) and x1 (off). One
release tags both discs as disc 1 under different album names; the
album takes the name Jellyfin would give it.

## P23.8j2b: subtitle appearance

jellyfin-web's subtitle appearance for the text subtitles our player
draws: font (its seven), weight, text colour (its ten), background (the
theme's translucent box, none, black or white), shadow (its five) and
line position (-16 to 16: negative counts up from the bottom, the rest
down from the top), on the subtitles settings page beside the text
size. `SubtitleStyle` keeps each in the browser under its own key, every
value one of a fixed list, and the player sets them as `--subtitle-*`
CSS variables on the layer; with none set the theme's look is
unchanged. ASS and SSA keep their own styles. Checked in a browser with
an external SRT: the defaults render as before, and a styled run showed
yellow, bold typewriter text with a uniform outline and no box, two
lines from the top.

## P23.8k: branding

The server's branding reaches our pages as jellyfin-web's: the custom
CSS in every page's head and the login disclaimer under the sign-in
form. A middleware on the page routes (not the files) reads
`/Branding/Configuration` once per request into `PageBranding`, which
`Caller::branding` hands to the page shell; the CSS's `</` is written
`<\/` so that it cannot end its style element, and the style element is
always there so that navigation.js can copy a new page's CSS in when it
swaps pages. The disclaimer is markdown (pulldown-cmark, new, MIT; its
`html` feature only), rendered where jellyfin-web uses markdown-it and
DOMPurify, except that HTML in it shows as text rather than being
sanitized; links open in a new tab, and only web, mail and relative
links lead anywhere. The display settings page gains jellyfin-web's
per-browser custom CSS (`{user id}-customCss`, a text area; the
LocalSettings island now handles text areas) and the switch that drops
the server's (`{user id}-disableCustomCss`); navigation.js applies
both, the browser's own as an adopted stylesheet after the page's. The
dashboard gains a Branding page: the disclaimer, CSS and splash screen
switch as a settings form over the `branding` named configuration, and
the splash screen image shown while enabled, uploaded and deleted
(`/Branding/Splashscreen`). Checked in a browser: the server's CSS on
the sign-in and dashboard pages, a changed CSS applied by the next page
swap, the browser's own CSS winning, the switch dropping the server's,
also after a reload.

## P23.8l: library display and trickplay settings

Two dashboard pages over `/System/Configuration`, with only the
settings the server acts on. Libraries > Display: the folder view,
specials within seasons, grouping movies and shows into collections,
external content in suggestions. Playback > Trickplay (in
`TrickplayOptions`, which `SettingsKind::scope` points the form at):
the widths (a new `FieldKind::NumberList`), the interval, the tile
width and height, the JPEG quality. Left out as doing nothing here:
jellyfin-web's NFO page (we write no NFO files, ADR 0018), its date
added choice (our scans take the file's write time), and the trickplay
hardware acceleration, key-frame-only extraction, scan behaviour,
priority, threads and qscale (our generator decodes natively).

## P23.8m: user policy fields

A user's dashboard pages gain the policy fields left out before. The
Profile tab: the user's image (the profile page's image block, now
shared, posting to the user's own routes), SyncPlay access (create and
join, join, none) and where media may be deleted (all libraries, or the
ticked ones: an `AccessList` like the library and device access, whose
help text is now optional). The Parental Control tab: access schedules
as jellyfin-web's (a day, every day, weekdays or weekends, from and to
a half hour), each with a form removing it and a form adding one that
refuses an end before the start. The sign-in provider stays the
Sign-in tab's (ADR 0063) and the single password reset provider is not
offered, as jellyfin-web hides a choice of one. `UploadedImage` reads a
form's posted image for the profile, branding and user pages.

## P23.8n: per-library audio and subtitle defaults

Our own (user decision 2026-12-16): each user can give a library its
own audio language, subtitle language and subtitle mode, each set or
following their settings (anime in Japanese with English subtitles, TV
in English without). A `library_track_defaults` table (migration 0044,
a row only while something is set) and
`/foxden/Users/{userId}/LibraryTrackDefaults` (list; set one library),
under a new extension switch `LibraryTrackDefaults`, on by default.
`MediaBatch` loads the user's rows once per batch and puts the item's
library's values (`TopParentId`) before the user's own when it picks
the default tracks, so every client gets them through
`DefaultAudioStreamIndex` and `DefaultSubtitleStreamIndex`;
remembered selections still win. foxden-web's playback page gains the
audio language per library and its subtitles page the subtitle
language and mode, each "as my settings" by default (`LibraryDefaults`,
libraries of videos only; each page's form keeps the other's part).

## P23.8o: missing episode warning

Our own (user request 2026-12-16; Jellyfin goes on silently). When the
episode the player would play next does not follow the one playing,
`EpisodeGap` (foxden-web, built with the player's target) names what
seems to be missing: episodes of the same season between the two
(after a multi-episode file's last number), the first episodes of the
next season, or a whole season skipped. Specials and unnumbered
episodes are never checked, and a season's length is not known, so a
season's missing last episodes are not caught. The "Up next" card shows
the warning (even with the card switched off) and the episode does not
play on by itself; "Start now" still goes on.

## P23.8p1: equalizer profiles on the server

Our own (user requests 2026-12-16). foxden-core's `EqualizerSettings`
(a preamp and up to 64 `EqualizerFilter` bands: peak, low and high
shelf, low and high pass, each with a frequency, gain and Q, checked
against sane ranges) and its reader for AutoEQ's `ParametricEq.txt`
(EqualizerAPO's format; `OFF` filters and comments skipped, anything
else refused with its line number). An `equalizer_profiles` table
(migration 0045; the bands as JSON) and
`/foxden/Users/{userId}/EqualizerProfiles` (list, add, import, replace,
delete) under a new `Equalizer` extension switch, on by default. The
import is read on the server so every client, and the planned phone
app, reads files alike. Which profile is active stays each device's
choice.

## P23.8p2: the equalizer in foxden-web

A settings tab, Equalizer (`/web/settings/equalizer`): the user's
profiles, each with its frequency response drawn on the server (an SVG
from the same biquads the players use, preamp included) and its bands;
the profile this device plays with (local storage, through
`LocalSettings`, which now announces each change to the page's islands
as `foxden-local-setting`); an AutoEQ import, pasted or chosen as a
file, which the server reads and whose refusals show with their line;
deleting. `EqualizerChain` (owning the player's audio context): a
preamp gain node, then one `IIRFilterNode` per band with the RBJ
cookbook's coefficients at the context's rate (the built-in shelves
ignore Q), then the speakers. The music player puts it behind each
deck element's normalization gain, so elements are routed when a
profile is active even at unity gain; the video player routes its
element only once a profile is active and the context runs. Both load
the profile on start and again when the settings page changes it. mpv
in the desktop app is not covered yet.

## P23.8q: disc folders for badly tagged albums

Our own (user decision 2026-12-16). A scan step (`fix_disc_folders`,
before the albums take their tracks' values): where an album's tracks
all sit in two or more disc folders and the tags do not tell the
folders apart, the folders number the discs (foxden-naming's new
`disc_folder_number`); where the tracks' album tags differ only by a
disc suffix, it is dropped, so the album is named once. Well tagged
albums and locked tracks are untouched. A server-wide switch, on by
default, in `library.toml` behind `/foxden/Library/Settings`, shown on
the dashboard's library display page. Found and fixed on the way: a
"replace all metadata" refresh did not read the files again, so tracks
lost every tag value (artists, album, numbers); a full metadata
refresh now reprobes, and a replacing one applies the tags over the
values kept. The album page lists only an album's tracks (a rip's
`.m3u` files showed among them). Checked on a real two-disc rip tagged
disc 1 throughout.

## Fix: series cards in Latest, square music cards

From the user's first look at a release build with real media.
- `/Items/Latest` gave an episode alone when only one of its series'
  episodes was among the newest items, as Jellyfin does; and Jellyfin's
  window (items no older than the last group's newest) leaves the last
  series a single episode however many came with it. Series now show
  as the series even for one new episode, as albums always did (a
  departure from Jellyfin, user decision; the DTOs are unchanged).
- Music cards (albums, tracks, artists) are square whatever their
  cover's shape, so rows line up; a display setting ("Square music
  covers", `foxdenSquareMusicCards` in the display preferences), on by
  default. Pages now hand the user's display choices to their
  components as context (`Page.display`), as they do spoiler
  protection.

## Fix: Phase 23 check-in leftovers

User decisions at the end-of-phase check-in (2026-12-16).
- A playlist's `CanDelete` in item DTOs follows the delete route's
  rule (`Playlist.CanDelete`: its owner or an administrator, whatever
  the content-deletion permissions), from the owners of the page's
  playlists loaded once (`PlaylistAccessRepository::owned_by`).
- `LocalAddress` and the auto-discovery answer carry the port the
  server really listens on (`ServerEnvironment.listen_port`), so a
  server started with `--bind` on another port than the configured one
  sends clients to the right place.
- Remote control's missing commands (fullscreen, the TV layout's keys)
  stay known limits; the repository keeps its folder name.
- The development databases from before the rename (`jf` and two
  experiments') were dropped; docs/dev-environment.md names
  `foxden_dev`.

## Fix: people keep their stored ids

User decision at the Phase 23 check-in (2026-12-16): make person ids
robust rather than repair them. A person's id was worked out from their
name wherever needed, and the result changes with
`EnableNormalizedItemByNameIds`; a changed id for a known name made
every save crediting them fail (`people.name` is unique, so the new id
was never inserted, and the credit's foreign key broke). Now the
worked-out id is only a new name's: saving credits maps each name to
its stored id in the same statement, the person lists and
`/Persons/{name}` read stored ids (`ItemRepository::person_id`,
`PersonName`), and the by-name refresh makes `Person` items with them.
Three page tests no longer delete the fixture's people to get past the
failure.

## Fix: the home page no longer blinks on live refreshes

Reported by the user from the release build: a few seconds after each
track change the whole home page blinked. A track change changes the
user's data, the server says so over the socket, and the live page
(`data-live-refresh`) was fetched and swapped in whole two seconds
later, drawing every cover again. `navigation.js` now fetches it and
patches the page in place (`refreshLive`, `patch`): an element whose
tag, attributes and child count match is kept and its children
compared, anything else replaced (and its islands hydrated); an unseen
change leaves the page untouched. Checked in headless Chromium: a
favourite elsewhere changed nothing, a played episode changed only its
series' badge, the covers stayed the same elements.

## P24.1: measuring a large library

Phase 24 planned (user request 2026-12-17). `scripts/measure-large-library.py`
writes a synthetic media tree (94k files, 120k items, 116k credits at
the default size), runs the release server on its own database, writes
user data for five users directly, and reports the first scan, the
median and 95th percentile of 33 API requests and 12 foxden-web pages,
and an unchanged rescan. The baseline is in docs/performance.md: the
home page takes 1.1 s, almost all of it next up (0.96 s) and the shows'
latest row (0.37 s); the first scan 34 s, an unchanged rescan 20 s.

## P24.2a: Next Up on a large library

960 ms to 74 ms on the 120k-item library (the home page 1121 ms to 286
ms). Next Up loaded the full items of every episode of the 120
recently watched series (14,400) to choose one each: it now loads
outlines (`ItemRepository::episode_outlines`) and then the chosen
episodes; without a total the series go in batches (the page size,
then doubling) until the page is full. `item_get.sql` ordered by
`array_position`, quadratic in the ids (460 ms for 14,400); it joins
`unnest ... WITH ORDINALITY` instead, and fetching an id twice gives
it once. The recently watched series query fell to a generic plan from
its sixth run (40 ms to 210 ms): reshaped to start from the user's
played episodes and check each one's ancestors, 30 ms under either
plan. Forcing custom plans for every statement was measured and
rejected (item pages 15 to 25 ms slower). The harness gained `--reuse`
to time requests again without a new scan.

## P24.2b: library filters by the library column

A query under a library filtered its items through `item_ancestors`,
an index probe per candidate. Every item stores its library
(`top_parent_id`, the same membership: checked on every database at
hand), so foxden-db now looks up which of a query's ancestors are
libraries (`known_libraries::fill`, one small query, filling
`ItemQuery::known_libraries`) and, when all are, filters by
`top_parent_id` (leaving the library itself out). On the 120k-item
library: the home page 286 to 154 ms, latest shows 238 to 109, latest
music 137 to 45, filters 97 to 49, the series list 97 to 53, albums
63 to 26, library pages 15 to 50% faster; album artists 90 to 118 ms,
fixed next. A foxden-db test compares both paths.

## P24.2c: by-name lists stop at the first use

By-name lists under a library (album artists, studios, genres, a
filter's values) kept the names among every value the library's items
use (`clean_name IN (SELECT ...)`), which listed all 39,000
album-artist links first. `UsedBy` now writes a correlated `EXISTS`
per by-name item, stopping at its first use (the inner query's items
are `i` as well, so the outer row is reached through `by_name`). On
the 120k-item library album artists went from 118 to 31 ms (89 before
P24.2b), studios from 26 to 13 ms.

## P24.2d: Latest groups outlines

`ItemRepository::episode_outlines` became `outlines` (adding the
parent, `is_folder` and the date added) and Latest groups its
candidates as outlines, loading in full only the items it shows (16
instead of 1,777 for the shows' row): latest shows 108 to 100 ms,
latest music 47 to 41 ms. The rest is the cutoff query (48 ms), which
reads every unplayed episode; a stored per-series date would be needed
to go further and was not judged worth it.

## P24.2e: foxden-web pages fetch together

The library page awaited the shell, the folder, the listing, the
filter dialog's values (`/Items/Filters`, 50 ms on the large library),
the narrowing name and a playlist's tracks one after another; the item
page likewise its shell, item, sections, lists, playback target and
theme media. Both now `join!` what does not depend on something else.
On the 120k-item library: library pages 90-110 ms to 55-71 ms, item
pages 36-47 ms to 28-35 ms.

## P24.2f: libraries scanned at once no longer deadlock

Profiling the unchanged rescan of the large library showed the shows
library failing with "deadlock detected" on `item_values`: libraries
scan at once, and each batch upserted its genres and studios with `ON
CONFLICT DO UPDATE ... WHERE clean_value differs`, which locks every
conflicting row even when nothing changes, in the hash order of
`SELECT DISTINCT` (different for sets of different sizes). Values are
now inserted sorted with `DO NOTHING`, and a separate `UPDATE` fixes
only rows whose clean value is stale (from before migration 0010);
people are inserted sorted by name. A foxden-db test reproduces the
deadlock on the old statements. The unchanged rescan now completes all
three libraries in 8.9 s (19.8 s in the baseline). The release
server's logs held no deadlock.

## P24.3: the large library measured again

The whole harness again after P24.2a-f: home page 1121 to 174 ms, next
up 960 to 83 ms, latest shows 368 to 98 ms, library pages 124-185 ms
to 62-80 ms, album artists 155 to 36 ms, first scan 33.9 to 14.3 s,
unchanged rescan 19.8 to 10.6 s. The harness's libraries now take no
pictures from the (fake) videos: the picture queue trying each one ran
through the baseline's timings. Left open for the user: a rescan's
peak memory (1.3 GB here), as a scan holds each library twice and
scans all at once.

## Phase 24 closed

The user judged a rescan's 1.3 GB peak acceptable for a 120k-item
library, so the scan is not reworked to bound it. Phase 24 is done.

## P25.1: resource use measured

`scripts/measure-resources.py` runs the release server over a real
media folder (read only, its own database) and samples its memory, its
CPU, its ffmpeg children and the GPU every second while it idles and
while scripted clients play directly or through transcodes (GPU path,
then ffmpeg with the Vulkan driver hidden), and idles on the Phase 24
library after start, browsing and a rescan. It waits for the tasks a
scan queues (intro detection) before measuring idle, and signs players
in one at a time (parallel sign-ins from one address are refused).
Findings in docs/performance.md: idle and direct play are cheap; the
server keeps its peak memory when idle, mostly glibc arenas (jemalloc
by `LD_PRELOAD` idled at 251 MiB where glibc kept 569).

## P25.2: no change

The user judged the numbers good enough: the memory kept after peaks
stays, and the allocator stays glibc's. Phase 25 is done.

## P26.1: streamed files read 256 KiB at a time

Direct play, downloads, attachments, logs and progressive transcodes
streamed files through `ReaderStream::new`, whose 4 KiB reads each
went through tokio's blocking pool: 216 MB/s at 9 CPU seconds a GB.
`file_response::body_from_reader` reads 256 KiB: 2.9 GB/s at 0.5.
Measured by downloading an episode from a release server (numbers in
docs/performance.md); Phase 26 (Unix integration) starts with it.

## P26.2: background work at low priority

New L1 crate `foxden-os` (Linux facilities, no-ops elsewhere):
`thread_priority` (lower a thread to nice 19, run borrowed work on a
lowered scoped thread, start a child from one) and `background` (a
second tokio runtime whose threads start lowered). Library scans, the
scheduled tasks and the picture queue run there, with
`AppState::for_background` giving them a second database pool
(`Database::another_pool`, lazy, same limits), as connections are
driven by the runtime that opened them. The scan's CPU steps, probes,
pictures, loudness, the intro comparison (it ran on an async worker)
and the ffmpeg of intro detection and frame sampling run lowered.
Lowering only the blocking parts first moved 1.7 of a rescan's 45 CPU
seconds; with the whole scan on the runtime, on two cores requests
during a rescan stay at p95 24 ms (48-73 before), the rescan as long.

## P26.3: systemd readiness, watchdog and journal logs

`foxden_os::SystemdNotifier` sends `READY=1` once the listeners are
bound and the database is migrated, `WATCHDOG=1` twice per
`WatchdogSec` from the main runtime, and `STOPPING=1` when shutdown
starts (datagrams to `NOTIFY_SOCKET`, paths or abstract names; nothing
without it). `foxden_os::journal_stream` tells when stdout is the
journal (`JOURNAL_STREAM`): the console log then leaves out timestamps
and colours, and colours are written only to a terminal (they ended up
in redirected logs). The documented unit is `Type=notify` with
`WatchdogSec=30s`. Checked as a transient user unit: `systemd-run`
returned once the server was ready, the watchdog timestamp advanced,
and a stopped (`SIGSTOP`) server was killed with result `watchdog`.

## P26.4: ffmpeg in a Landlock sandbox

`foxden_os::Confinement` starts a child from a thread made for it,
lowered for background work and confined with Landlock (the `landlock`
crate, ABI 6 best effort): reads of the system's folders, the program's
own and those it names, `/dev` for the GPU, writes only where it names,
TCP only when allowed, signals and abstract sockets scoped. Transcodes
(HLS, segment-parallel, progressive) take `EncodingJob::confinement`
(the media's folder, or the network for a URL; sidecar subtitles and
audio; the burnt-in subtitle and its fonts; the output folder); intro
detection, loudness and the frame samplers read the file's folder
only. `thread_priority::spawn_lowered` gave way to it.
`FOXDEN_SANDBOX=off` starts ffmpeg unconfined. Checked by the full
suite (fixtures confined too; one fixture's source outside its allowed
folder failed until named), an ASS burn-in of a real episode (output
identical to an unconfined run) and the resource harness's real
ffmpeg transcodes and intro detection.

## P26.5: readahead hints for streamed files

`foxden_os::readahead::advise_sequential` gives `POSIX_FADV_SEQUENTIAL`
to every file body `file_response` streams (direct play, downloads):
Linux doubles the readahead window, fewer and larger reads for spinning
disks serving several streams. Probes keep the default (they jump
between headers and index). From the page cache nothing changes
(2.8 GB/s); cold spinning-disk reads could not be measured here.

## P26.6: TCP_NODELAY

foxden-server serves TCP through `NoDelayListener`, which sets
`TCP_NODELAY` on every accepted connection (axum's accept, with its
retries, underneath): no Nagle hold-back of a response's last small
packet behind a client's delayed acknowledgement. `TcpConnection`'s
connect info implements it for that listener (axum's `tap_io` collides
with it, docs/pitfalls.md). The Unix socket has no Nagle. Not measured:
hyper writes most responses in one go, so the stall is occasional;
this removes it. Phase 26 is done.

## P27: LTO and a PGO trial

`scripts/measure-large-library.py` reports the server's CPU time per
part and times `--rescans N`. Three builds compared on the Phase 24
library (two alternating rounds) and real media: fat LTO with one
codegen unit cut first-scan CPU 13% and the binary from 163 to 97 MB;
PGO on top (trained on the same runs, system `llvm-profdata` matching
rustc's LLVM) reached 20%; request times, streaming and music
transcodes did not move. User decision: LTO in `[profile.release]`
(an incremental release build goes from 1m35 to about 8 minutes), no
PGO. The real-media runs found that a cold first scan reads every
Matroska file in full for ADR 0021's subtitle extraction: Phase 28.

## P28.1: subtitle extraction off the scan

The scan's probe hook only queues files with embedded text subtitles
(`SubtitleExtractions::queue_probed`); one worker on the background
runtime (`run_queue`, started beside the picture queue) extracts them a
file at a time, skipping any a playback already extracted. A cold first
scan of the real-media test library went from 313 s to 14 s; the
subtitles follow in the background. ADR 0021 amended.

## P28.2: subtitles read through the Cues

`MatroskaDemuxer::read_through_cues` reads selected subtitle tracks
from the blocks their cues point at (`CueRelativePosition`) when
mkvmerge wrote the file (`WritingApp`, or its `no_variable_data` mark):
it cues every keyframe, and subtitle blocks all are. Other files are
walked as before. `SourceDemuxer::read_through_index` uses it for
subtitle extraction. On 120 real episodes the 96 mkvmerge ones read
823 MB in 17 s instead of 108 GB in 312 s, with the same packets as
the walk in every file; mkvmerge 3.2 (2010) wrote no subtitle cues.

## P29.1: the read-only server

`foxden_os::ProcessLock` restricts the calling thread and all it later
starts with Landlock, handling only the write rights and executing:
reads stay open. foxden-server's `server_lock` applies it at the top of
`main`, before the runtime starts: writes below the data, configuration,
cache and log folders, `TranscodingTempPath` and `MetadataPath`, the
socket's folder, the temporary folder and `/dev`; programs from the
system's folders, ffmpeg's and the server's. While locked, `CanDelete`
is false for all but collections and playlists (a client's delete gets
Jellyfin's 401), `SaveTrickplayWithMedia` counts as off, and a restart
under systemd exits with 75 for a fresh start
(`RestartForceExitStatus=75` in the documented unit). foxden-web's
deletion settings carry a hint. ADR 0070. Checked on a release server:
a fixture library (delete refused, file kept; playlists deleted;
backup written; burn-in and WebVTT subtitles) and the real-media
playback and transcode scenarios on ffmpeg and the GPU.

## P30.1: README

`README.md`: Foxden as an API-compatible Rust rewrite of Jellyfin
10.11; what it adds (GPU transcoding without ffmpeg, native media
handling, built-in skip segments, subtitles ready at playback, the new
web client, LDAP/OIDC, guest links, remote channels, performance, the
importer, out-of-process plugins); what differs (an *arr manager owns
read-only media, a reverse proxy, PostgreSQL, Linux first, what is left
out); installing from the release or from source; start-up options and
where settings live.

## P30.2: alpha 0.1 release

Tag `v0.1.0-alpha` on GitHub, a pre-release: a tarball with the LTO
release server, the web client (`web/`, from `cargo xtask web-build`),
the README and the licence, and its SHA-256. Built on a rolling
distribution, so it needs a glibc (2.43) and libraries as new as that;
P30.3 makes portable builds. Smoke-tested from the unpacked tarball
(web client and API served, the lock in force).

## Browser checks in the repository

The web client's browser checks were scripts in `.agent-tmp/web/` on the
old development container and were lost with it; four are written again
and committed. `cargo xtask web-check [name...]` builds the debug server
and a dev web client, makes database `foxden_web_check` on
`DATABASE_URL`'s server, starts the server under `target/web-check/` and
runs `crates/foxden-web/checks/run.mjs` with node: media made by
jellyfin-ffmpeg (a 60 s movie with an ASS track and an attached font, an
album of two tracks), the server set up through the API, each check in
headless Chromium through a small DevTools Protocol client
(`browser.mjs`, no npm packages). Checks: `native-video` and
`native-music` (the desktop apps' mpv bridge, emulated by
`fake-shell.js`), `navigation` (a playing video docks and comes back,
music plays on across pages, no reload), `ass-render` (the canvas
against libass at the canvas's size: ink boxes within 2%, ink amount
within 25%; first run 1.2/255 mean difference). xtask gains sqlx, tokio
and url.

## PLAN.md kept local; docs/architecture.md

PLAN.md leaves the repository (gitignored, the maintainer's local copy):
its phases and work-splitting rules matter only to the maintainer's
sessions. Its sections 1-3 (fixed decisions, workspace layout,
architecture and quality rules) move to `docs/architecture.md` with
their numbers, refreshed: the crates added since (foxden-ass, foxden-os,
foxden-sync-play, foxden-import, the test crates), the current scope,
phase scheduling dropped. Code comments and docs now cite
`docs/architecture.md section N` for those sections and bare step ids
(recorded in HISTORY.md) for steps.
