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
- P0.1: workspace bootstrap (14 crates, lints, deny.toml, ADR 0001, docs).
- P0.2: toolchain + Leptos hello-world jf-web served by jf-server.
- P1.1: xtask check-layers + spec-report.
- P1.2: gen-model enums (92 string enums) + string_enum! macro.
- P1.3: JfGuid/JfDateTime wire primitives + PascalCase enum variants.
  (Details for P0.1–P1.3: HISTORY.md.)
- P1.4a: object-schema generator core (xtask/src/gen_model/{naming,objects}.rs;
  leaf = object schema whose fields ref no other object schema; $ref to
  enums ok). Generates `generated/objects.rs`: 161 leaf structs / 104
  non-leaf deferred; 1 inline-enum-without-allOf field deferred:
  TranscodingInfo.TranscodeReasons. Structs: derive Debug/Clone/Default/
  PartialEq/Serialize/Deserialize + #[serde(default)], explicit
  #[serde(rename)] per field, snake_case names (keyword → r#type),
  nullable → Option + skip_serializing_if. `--check` covers both generated
  files. jf-model: manual types gained Default; jf-model test
  object_struct_names_default_and_unknown_fields; xtask tests for
  snake_case + toy render. 31 tests total.

## Next
P1.4b: generate the 104 non-leaf object schemas into objects.rs —
recursive fields boxed (Box<T>), inline-enum fields resolved (incl.
TranscodingInfo.TranscodeReasons), and the 4 oneOf object schemas
(non-leaf: they ref object schemas). Keep `--check` green and all the
P1.4a gates passing.

## Notes / gotchas
- No commit hashes in this file; P0.1/P0.2 history in HISTORY.md.
- Toolchain: rustc/cargo 1.99.1; targets x86_64 + wasm32-unknown-unknown;
  trunk/sqlx-cli/wasm-bindgen-cli/jellyfin-ffmpeg under ~/tools (HISTORY.md).
- axum 0.8: `nest_service("")` at root rejected → use fallback_service.
  tower-http 0.7.1 ServeDir: no append_index;
  append_index_html_on_directories defaults true.
- clippy.toml: allow-unwrap-in-tests / allow-expect-in-tests = true (unit
  tests may unwrap); too-many-lines-threshold = 60.
- Workspace deps: P1.1 added cargo_metadata 0.23.1 (+ xtask anyhow,
  serde_json); P1.2 jf-model: serde, thiserror (dev: serde_json); P1.3
  jf-model: chrono, uuid; P1.4a jf-model: serde_json promoted to a normal
  dep (bare object fields render serde_json::Value). All workspace deps,
  no new versions.
- `cargo deny check licenses` warns "unmatched license allowance
  Unicode-DFS-2016" (pre-existing, check still exits ok).
- NamingOptions.cs is 913 lines → P2.2 is the one oversized sub-step.
- rustfmt.toml excludes `crates/jf-model/src/generated/**`: generator output
  is not rustfmt-stable (import order / attr splitting / `BasePluginConfiguration {}`);
  `cargo fmt --all --check` passes only with the exclude; do not remove it.
- crates.io API needs a User-Agent header (`curl -A ...`).
- P1.4 facts (from reference/): [DefaultValue] on enums only
  MediaStreamProtocol = "http"; [Flags] enums (ItemUpdateType,
  TranscodeReason, AudioIndexSource) absent from the OpenAPI spec; inline
  enum fields: 148 in schemas, 113 in parameters (query enum arrays:
  ItemFields 38, ImageType 31, BaseItemKind 23, ItemSortBy 13, SortOrder 12,
  MediaType 10, ItemFilter 7, LocationType 4, SeriesStatus 2, VideoType 2,
  GeneralCommandType 1, CollectionType 1, MediaSegmentType 1; all
  style/explode = "-").
