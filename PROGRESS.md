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
- P1.3: wire primitives in jf-model + PascalCase enum variants.
  `JfGuid(uuid::Uuid)` (manual/guid.rs): serializes 32 lowercase hex, no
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
  unchanged. jf-model deps: chrono, uuid (workspace). 26 tests passing
  (was 20; +6: JfGuid/JfDateTime tests, CollectionType `Unknown`).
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
P1.4 gen-model: object schemas (261; exactly one has no properties) →
`crates/jf-model/src/generated/objects.rs`. Field types from type/format/
$ref/items/nullable; JSON names PascalCase verbatim; $refs to enums resolve
to the P1.2 generated types; inline property enums map to the matching
component enum (148 inline-enum fields). Type mapping: string→String,
string date-time→JfDateTime, string uuid→JfGuid, int32→i32, int64→i64,
double→f64, float→f32, boolean→bool, $ref/allOf-single-ref→that type,
array→Vec, additionalProperties→HashMap<String,_>; nullable or not
required → Option. Property counts (non-null/nullable): allOf 139/82,
array 112/105, boolean 259/57, int32 104/140, int64 19/26, double 8/20,
float 0/9, object 5/19, string 98/477, date-time 28/31, uuid 93/23.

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
  jf-model: chrono, uuid (workspace deps, no new versions).
- `cargo deny check licenses` warns "unmatched license allowance
  Unicode-DFS-2016" (pre-existing, check still exits ok).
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
