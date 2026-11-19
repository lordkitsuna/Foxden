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
- Code style: `STYLE.md`; agent workflow: `AGENTS.md`.

## Plan
Phases 0–19 in PLAN.md. Current phase: 2 (Naming).

## Done
- P0.1: workspace bootstrap (14 crates, lints, deny.toml, ADR 0001, docs).
- P0.2: toolchain + Leptos hello-world jf-web served by jf-server.
- P1.1: xtask check-layers + spec-report.
- P1.2: gen-model enums (92 string enums) + string_enum! macro.
- P1.3: JfGuid/JfDateTime wire primitives + PascalCase enum variants.
  (Details for P0.1–P1.3: HISTORY.md.)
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
- P2.1: `jf_core::ExtraType`; jf-naming `common::{MediaType, EpisodeExpression,
  CaptureStyle}` and `video::{ExtraRule, ExtraRuleType, StubTypeRule,
  Format3DRule, FileStackRule, PartNumbering, StackMatch}`. Patterns compile
  once with a `(?i)` prefix (fancy-regex 0.20.2); `EpisodeExpression` uses
  builders (`named()`, `by_date(formats)`, `optimistic()`,
  `without_absolute_episode_numbers()`); IsByDate = `date_formats.is_some()`
  (formats in chrono syntax). Rule tokens are `&'static str` (tables are
  static). A regex that hits fancy-regex's backtrack limit counts as no
  match. 70 tests.

## Next
P2.2: `NamingOptions` (NamingOptions.cs, 913 lines): one module per table
group (extensions, flags/delimiters, episode expressions, extras/stub/3D/
stacking rules, clean strings), built once in a `LazyLock`; convert the
.NET DateTimeFormats to chrono; port NamingOptionsTest.cs.

## Notes / gotchas
- No commit hashes in this file; P0.1/P0.2 history in HISTORY.md.
- Toolchain: rustc/cargo 1.99.1; targets x86_64 + wasm32-unknown-unknown;
  trunk/sqlx-cli/wasm-bindgen-cli/jellyfin-ffmpeg under ~/tools (HISTORY.md).
- axum 0.8: `nest_service("")` at root rejected → use fallback_service.
  tower-http 0.7.1 ServeDir: no append_index;
  append_index_html_on_directories defaults true.
- clippy.toml: allow-unwrap-in-tests / allow-expect-in-tests = true (unit
  tests may unwrap); too-many-lines-threshold = 60; catch_unwind disallowed.
- Workspace deps in use: form_urlencoded (jf-api), cargo_metadata (xtask), anyhow, serde, serde_json,
  thiserror, chrono, uuid (jf-model); axum/tower-http/tokio/leptos (P0.2
  hello world). sqlx and tokio-util come back when Phases 3/4 need them.
- `cargo deny check licenses` warns "unmatched license allowance
  Unicode-DFS-2016" (pre-existing, check still exits ok).
- NamingOptions.cs is 913 lines → P2.2 is the one oversized sub-step.
- gen-model formats its own output with rustfmt (needs `rustfmt` on PATH).
- crates.io API needs a User-Agent header (`curl -A ...`).
- P1.4 facts (from reference/): [DefaultValue] on enums only
  MediaStreamProtocol = "http"; [Flags] enums (ItemUpdateType,
  TranscodeReason, AudioIndexSource) absent from the OpenAPI spec; inline
  enum fields: 148 in schemas, 113 in parameters (query enum arrays:
  ItemFields 38, ImageType 31, BaseItemKind 23, ItemSortBy 13, SortOrder 12,
  MediaType 10, ItemFilter 7, LocationType 4, SeriesStatus 2, VideoType 2,
  GeneralCommandType 1, CollectionType 1, MediaSegmentType 1; all
  style/explode = "-").
