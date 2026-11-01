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
- P0.2: toolchain + Leptos hello-world jf-web served by jf-server (details: HISTORY.md).
- P1.1: xtask skeleton, two commands in xtask/src/{main,layers,spec_report}.rs:
  `cargo xtask check-layers` (PLAN 3.1 layer table as a const; pure
  `check(graph) -> Vec<Violation>`; graph from cargo_metadata `no_deps()`:
  workspace members, path deps only, normal+build, no dev; xtask exempt;
  jf-server's "everything" excludes jf-model per the plan's jf-model note;
  unknown crate is a violation; exit 1 on violation) and
  `cargo xtask spec-report [spec.json]` (serde_json; pure `report(&Value)`:
  schemas as object/string enum/integer enum/allOf/oneOf/anyOf/other-by-type,
  operations per HTTP method). `.cargo/config.toml` alias `xtask`. 9 tests.
- P1.2: `cargo xtask gen-model [--check]` generates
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

## Next
P1.3 gen-model: object schemas (261; exactly one has no properties) →
`crates/jf-model/src/generated/objects.rs`. Field types from type/format/
$ref/items/nullable; JSON names PascalCase verbatim; $refs to enums resolve
to the P1.2 generated types. No inline enums or DefaultValue handling yet:
148 inline-enum fields in the spec, handled in P1.4 along with
DefaultValue (only MediaStreamProtocol, defaults to "http").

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
  serde_json); P1.2 jf-model: serde, thiserror (dev: serde_json).
- NamingOptions.cs is 913 lines → P2.2 is the one oversized sub-step.
- crates.io API needs a User-Agent header (`curl -A ...`).
- P1.4 facts (from reference/): [DefaultValue] on enums only
  MediaStreamProtocol = "http"; [Flags] enums (ItemUpdateType,
  TranscodeReason, AudioIndexSource) absent from the OpenAPI spec; inline
  enum fields: 148 in schemas, 113 in parameters (query enum arrays:
  ItemFields 38, ImageType 31, BaseItemKind 23, ItemSortBy 13, SortOrder 12,
  MediaType 10, ItemFilter 7, LocationType 4, SeriesStatus 2, VideoType 2,
  GeneralCommandType 1, CollectionType 1, MediaSegmentType 1; all
  style/explode = "-").
