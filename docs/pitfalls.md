# Pitfalls and codebase rules

Facts learned while building that still matter. Search this file for your
area (`grep -n -i <word> docs/pitfalls.md`) before starting work in it, and
add to it in the same commit when a step teaches something new. Wire
details belong in `docs/wire-format.md`, decisions in `docs/decisions/`.

- Web client is Leptos islands (ADR 0007, user decision 2026-11-19);
  images get JPEG XL output when asked (ADR 0008). Phase 15 starts with a
  prototype (P15.3, after the skip-segment server steps P15.1–P15.2).
- Generated names for acronym properties are awkward (`enable_i_pv4`,
  `enable_u_pn_p`); fix in gen-model's snake_case when convenient.
- `.NET ToLowerInvariant` vs Rust `to_lowercase` may differ for rare
  characters (final sigma, dotted I) in case-insensitive item ids.
- axum 0.8: `nest_service("")` at root rejected → use fallback_service.
  tower-http 0.7.1 ServeDir: no append_index;
  append_index_html_on_directories defaults true.
- axum reads `Bytes`/`Json` bodies only up to 2 MB unless told
  otherwise; `foxden_api::api_router` sets 1 MiB for every route, and
  its `BODY_LIMITS` table gives others theirs (`DefaultBodyLimit` per
  route row): 64 KiB for anonymous routes, 4 MiB for JSON documents,
  Kestrel's 30 000 000 bytes for uploads (base64 images, subtitles,
  lyrics). A new route taking a larger body needs a row there; an
  anonymous one taking a body should get the small limit. `JsonBody`
  parses a body over 256 KiB on a blocking thread (the lenient reader
  builds a `serde_json::Value`, many times the body's size). A handler
  that reads a raw `Body` applies its own cap.
- `/health` takes a pooled connection (`Database::check_connection`),
  as Jellyfin's `DbContextFactoryHealthCheck` connects: 503 `Unhealthy`
  when it cannot, but a pool busy past its timeout counts as healthy.
  It is mounted in `api_router`, not `router_from`, because it needs
  the state.
- The official `postgres` image trusts every connection on its Unix
  socket; sharing that socket with the host needs
  `--auth-local=scram-sha-256` at initdb (docs/postgresql.md).
- nginx: a `proxy_set_header` or `add_header` inside a location drops
  every one inherited from the server block. Test proxy configs by the
  headers the server receives, not only by status codes
  (docs/reverse-proxy.md).
- clippy.toml: allow-unwrap-in-tests / allow-expect-in-tests = true (unit
  tests may unwrap); too-many-lines-threshold = 100 (advisory); catch_unwind disallowed.
- Workspace deps in use: form_urlencoded (foxden-api), cargo_metadata (xtask), anyhow, serde, serde_json,
  thiserror, chrono, uuid (foxden-model); axum/tower-http/tokio/leptos (P0.2
  hello world); sqlx (foxden-db), tokio-util (foxden-server).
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
- ffprobe prints `bits_per_raw_sample` and `refs` from its own decoder
  context (`avcodec_open2` after copying the stream parameters), not from
  the stream; everything else comes from the stream after
  `avformat_find_stream_info`.
- Audio decoders with `AV_CODEC_CAP_CHANNEL_CONF` (AAC, AC-3, MP3 ...)
  decode the first packet during `find_stream_info`, so their layout,
  profile and bit rate are the first frame's. HE-AAC signalled only inside
  the frames (implicit SBR/PS) cannot be seen from headers.
- `avcodec_open2` fills a missing bit rate for fixed-width codecs (PCM)
  with sample rate × channels × bits.
- jellyfin-ffmpeg's libfdk_aac is built without SBR: no HE-AAC encodes.
- Fixture stems must be unique: each clip's oracle is `<stem>.ffprobe.json`
  (the test fails on a collision and on any clip it does not list).
- DTS beyond the core (DTS-ES, 96/24, DTS-HD HRA/MA, DTS:X, Express) is
  left to ffprobe: its profile and layout come from deep inside XLL/LBR
  data, and jellyfin-ffmpeg cannot encode it for fixtures. ffmpeg looks
  for the extension substream at the core frame size rounded up to 4.
- A scan's ffprobe fallback (`ProbeResult::from_ffprobe_json`, ADR 0009)
  leaves empty what only the native readers fill: `raw_tags`, `pictures`,
  `peak_bitrate`, `keyframes`. Read them as unknown, not as "the file has
  none"; the `ProbeHook` does not run on such results. `FfprobeRunner`
  blocks (a std child and reader threads): call it from blocking threads.
- MP4 `mlpa` (TrueHD) sample entries hold the sample rate as a plain
  32-bit integer, so the 16.16 read gives 0; the decoder's rate comes from
  the major sync.
- The dca encoder rejects some bit rates for stereo (256k fails, 384k
  works).
- Jellyfin deserializes ffprobe ints into non-nullable `int`s, so streams
  carry defaults: audio level 0, `IsAVC` false, subtitle width/height 0,
  audio channels 0. The normalizer keeps those as `Some`.
- .NET `TimeSpan.TryParse` rejects more than seven fraction digits, so
  in Jellyfin mkvmerge's `DURATION` tags (nine) never give a bit rate. We
  cut the fraction to ticks instead (ADR 0012).
- HDR10+ (`Hdr10PlusPresentFlag`) comes from the first frame's side data
  (`-show_frames`), which the probe result does not carry yet.
- .NET `OrdinalIgnoreCase` uppercases one character at a time (simple
  mapping): `ß` never equals `SS`. Use `foxden_core::ordinal_ignore_case`, not
  Unicode case folding, wherever Jellyfin compares ignoring case.
- Anything kept per user name (the login throttle's accounts) keys the
  name by `foxden_core::normalize_username`, as the user lookup does, not
  `to_lowercase`: `ı` (dotless) and `ſ` (long s) upper-case to `I` and
  `S`, so lower-casing gives one user several keys.
- Files that may hold secrets (configuration TOML, password-reset PINs)
  are written with `config_store::write_private` (mode 0600 whatever the
  umask), not `fs::write`.
- `TimeSpan.FromSeconds(double)` truncates to ticks (.NET Core 3.0+), and
  `Math.Round` rounds half to even.
- Tag dates follow `DateTime.TryParse` only for ISO 8601 and invariant
  `MM/dd/yyyy` forms; .NET also takes month names and other layouts.
- quick-xml 0.42: `QName::as_ref()` is `&str` (compare with `"dict"`, not
  `b"dict"`), and entity references arrive as separate `GeneralRef`
  events (resolve with `resolve_char_ref` / `escape::resolve_xml_entity`).
- Jellyfin's `iTunMOVI` reader processes a key's values only when the
  next `<key>` starts, and every processed key replaces `People`. We
  process every key and add the credits up (ADR 0012).
- Data fixes against Jellyfin (ADR 0012), all in foxden-probe's normalizer:
  iTunMOVI keys, WTV premiere date from `WM/MediaOriginalBroadcastDateTime`
  (Jellyfin parsed the release year), whitelisted artists replaced by the
  first delimiter (Jellyfin's `|` left a "|" artist), nine-digit
  `DURATION` tags.
- The dev PostgreSQL can stop between turns (stale pid file): run
  `pg_dev_start` when sqlx macros report "Connection refused".
- NFO files are read as Jellyfin's `StreamReader(stream, Encoding.UTF8)`
  reads them (`local_metadata::decode_text`): a UTF-8 or UTF-16 byte order
  mark, else UTF-8 with U+FFFD for bytes that do not decode. A Latin-1
  file loses its accents but keeps its metadata; skipping it (as before
  the 2026-12-22 audit) also retried it on every scan.
- NFO readers: a failed `Enum.TryParse` (e.g. `<actor><type>`) leaves
  the default value, so an unknown person type is `Unknown`, not Actor.
  Empty elements (`<tagline />`) still set the field to "".
- NFO `<aspectratio>`: Jellyfin's parser sets `AspectRatio`, but its
  metadata merge (`MergeBaseItemData`) leaves the field out, so the
  NFO's value never reaches the stored item; only an edit does. We merge
  it as the other text fields (P35, ADR 0012). `<fileinfo>`'s
  `<aspect>` stays ignored with the rest of `<fileinfo>`.
- NFO provider-id elements (`<tvdbid>`, `<imdb_id>`...): Jellyfin accepts
  those of the providers registered for the item kind; we accept every
  built-in provider for every kind (values only, ADR 0012).
- Seasons read `tvshow.nfo` too in Jellyfin (`SeriesNfoSeasonProvider`,
  also named `Nfo`, after the `season.nfo` reader): only
  `<namedseason number="N">` matters for them, and it names the season
  only when the season has no `season.nfo`. The file counts as
  metadata even without an entry for the season (the season is marked
  refreshed). `build::SeriesNfoSeasonProvider` does the same.
- NFO `<trailer>`: only Kodi YouTube add-on links are kept, as YouTube
  watch URLs, in the item's `data` under `RemoteTrailers` (Jellyfin's
  shape, `[{"Url": …}]`), which the `RemoteTrailers` field returns.
- Jellyfin's audio extensions (`NamingOptions`) include the playlist
  formats `.pls` and `.xsp`, so it lists such files as tracks that
  cannot play; ours leave them out.
- Local metadata merge (`metadata::apply_local_metadata`): Jellyfin
  seeds the scan's temporary item with the path's season number, so the
  path beats `<season>` in an episode NFO. We let the NFO win (docs/architecture.md
  section 1: identity comes from the NFO); without an NFO season the
  path's stays. Runtime from metadata never reaches audio or video items
  (the probe owns it). Audio tags merge with `metadata::apply_audio_tags`,
  whose premiere-date year fallback lives there, not in the reader.
- When checking a mutation, confirm the sed (or Python replace) matched:
  `cargo fmt` rewraps lines, and a replace that silently misses makes a
  test look weaker or stronger than it is.
- Before a mutation run, make sure the unmutated tests compile and
  pass: a script that counts a build error as a kill reports false
  kills when a new test does not compile.
- Item writes (`ItemRepository::save_many`, `save_ancestors`,
  `set_ancestors`) skip rows that are already right
  (`ON CONFLICT ... WHERE ROW(t.*) IS DISTINCT FROM ROW(EXCLUDED.*)`), so
  an unchanged rescan writes nothing. A caller that stamps
  `date_last_saved`/`date_last_refreshed` (or any value) on every save
  defeats this: change them only when something else changed. Tests check
  rows were not rewritten by comparing `xmin`.
- Not rewriting a row is not leaving it alone: `ON CONFLICT DO UPDATE
  ... WHERE` locks every conflicting row, its `WHERE` false or not, and
  the lock dirties the page, writes WAL and clears the page's all-frozen
  bit (the next vacuum reads it again); `xmin` does not show it. So the
  scan sends `save_many` only the items that are new or differ from
  their stored copy (`library_scan::is_new_or_changed`: the whole item
  as `get_many` reads it, lists and images included), and the ancestor
  statements leave out rows already right before `ON CONFLICT`
  (`WHERE NOT EXISTS`). A test proves a write path locks nothing by
  holding `SELECT ... FOR SHARE` on the rows in another transaction and
  running it under a timeout (`an_unchanged_rescan_locks_no_rows...`).
  Columns derived on save and not read back (`items.clean_name`,
  `item_values.clean_value`) are thereby rewritten only with a changed
  item: a change to `foxden_core::clean_name` needs the stored values
  recomputed once (a migration or a one-off rewrite).
- Batches bind one array per column through `unnest`; Postgres arrays
  cannot be ragged, so `text[]` columns travel as `jsonb[]` and come back
  with `ARRAY(SELECT jsonb_array_elements_text(...))`.
- Cargo does not rebuild when only a `query_file!` `.sql` file changes:
  touch the Rust file that includes it (mutation checks included).
- Scans re-read an NFO whose write time is newer than the item's last
  refresh. Tests must scan with a clock later than the files they wrote
  (`Utc::now()`), or every rescan re-reads and rewrites; an NFO with a
  future write time (clock skew) is re-read on every scan.


## Secrets and ffmpeg's command line

- ffmpeg command lines are logged (`ffmpeg_command`, the transcode
  logs) and are visible in the process list: never put a key, token or
  password on one. jellyfin-ffmpeg 7.1 has no way to read an input
  option such as `-headers` from a file (`-/headers` is refused); give
  ffmpeg a loopback relay that adds the secret instead, as
  `remote_relay` does for rustpiped's DASH streams (ADR 0010).
- Not every jellyfin-ffmpeg build has a DASH demuxer: it needs
  libxml2, which the Arch package's 8.1 build leaves out. Such a build
  answers any `.mpd` with "Invalid data found when processing input"
  and fetches nothing. Give ffmpeg HLS (fMP4 segments with
  `EXT-X-MAP` play), as `remote_relay` does. A test on a machine whose
  ffmpeg has the demuxer does not see the difference: to check, put
  `-format_whitelist` without `dash` in front of ffmpeg's arguments
  (a wrapper script, with `FOXDEN_SANDBOX=off` so the sandbox lets it
  run).
- ffmpeg's HLS reader seeks differently from a file's: after `-ss` it
  drops packets until a keyframe at or after the position, so the video
  starts at the next keyframe while the audio starts at the position
  itself. A player resuming there waits at the gap until the viewer
  seeks (2026-12-29). Files seek to the keyframe before. `hls_transcode`
  starts a relay's ffmpeg one segment of the video earlier
  (`RemoteRelay::seek_margin`: segments start on keyframes), and the
  web client's HLS loader jumps a seek over a late start of up to 10 s.
- The test app's router matches paths by case; `TranscodingUrl` says
  `/videos/`, so tests that follow it ask for `/Videos/` (the server's
  router takes either).

## Browse queries (foxden-db `ItemQuery`)
- `restrictions: None` sees everything, users' own libraries (P20.9)
  included: it is for the server's own work. A route building a query
  for a request sets `Some(ContentRestrictions::for_viewer(user))`, so a
  request with no user (an API key) still leaves the users' own
  libraries out; `ContentRestrictions::default()` is a user with every
  folder (the library scope narrowed), not "no user".
- Jellyfin derives "likes" from the user's rating (`Rating >= 6.5`);
  `user_data.likes` is not read by queries. Unrated items are neither
  liked nor disliked.
- Genres, studios, tags and artists match on `item_values.clean_value`
  (`foxden_core::clean_name`), and ids of by-name items (Genre, Studio,
  MusicArtist) through the item's `clean_name`. Test fixtures that insert
  `item_values` by hand must set `clean_value`.
- Library access applies strictly only to queries with no parent and no
  ids (Jellyfin `AddUserToQuery`); otherwise items in other libraries are
  dropped and items outside every library pass (ADR 0015).
- Name ranges (`nameStartsWithOrGreater`, `nameLessThan`) compare the
  lowercased sort name byte-wise (`COLLATE "C"`), as SQLite does.
- Parental rating scores come from the *server's* `MetadataCountryCode`
  (`GetRatingScore(rating)` without a country), not the library's. The
  rating is the first custom rating up the display-parent chain (episode
  → season → series, else the parent folder), and only then the first
  official one. Extras have no parent, so they inherit nothing.
- `ratings.json` holds two `gb` systems (identical); Jellyfin's dictionary
  keeps the last one at the first one's position
  (`localization::rating_system` uses the last).
- Item list endpoint tests live in `foxden-api/tests` and use
  `foxden_api::api_router` (foxden-server may not depend on foxden-model, which the
  shape checks need).
- An `ItemQuery` with empty `ids` has no id filter: it matches every
  item. Return early before building one from a list that may be empty
  (`item_list::visible_items`, playlist expansion, collection checks).
- `ItemRepository::query` runs in a repeatable-read snapshot (two
  statements more) so the page and its total agree. Lookups without a
  total use `query_items` (the items) or `query_ids` (ids only);
  `item_list::root_id`, `parent_id` and `visible` answer with ids alone,
  and `parent` and the image routes' lookup load `ItemLists::BASIC`
  (never to be saved whole; the image routes save only images).

## Query plans on large libraries (Phase 24)
- sqlx prepares every statement once per connection, and PostgreSQL
  plans a prepared statement for its parameters only for the first five
  runs; after that it may keep a generic plan, which guesses an array
  parameter's matches. `ancestor_id = ANY($2)` with the libraries' ids
  matches nearly every item, the guess is a few hundred, and the
  generic plan reads every item through them (Next Up went from 85 ms
  to 260 ms on the sixth request). Measure a query past its fifth run
  (`scripts/measure-large-library.py` does), compare `SET plan_cache_mode
  = force_generic_plan` in psql, and shape the query so the generic plan
  cannot go wrong: start from the small side (the user's rows) in a
  `MATERIALIZED` CTE and check each row's ancestors (`ARRAY(SELECT
  ancestor_id ...) && $2`) instead of a semi-join over the libraries.
  Forcing custom plans everywhere was tried: it costs 15 to 25 ms of
  planning on each item page.
- Optional filters: `($n IS NULL OR column = $n)` reads well but leaves
  the generic plan unable to use the column's index. Build the statement
  with `QueryBuilder` from the filters given (`people_names`,
  `PlaybackDecisionRepository::list`, `ItemQuery`).
- Prefixes of `path`: the database's collation is not C, so a plain
  btree serves neither `starts_with` nor `LIKE 'x%'`, and with a
  parameter even a `text_pattern_ops` index needs the explicit range
  `path ~>=~ $1 AND path ~<~ $2` (`ids_under_path`). `items_path` is a
  `text_pattern_ops` index, which equality lookups use as well.
- A substring search (`/Persons?searchTerm=`) is `upper(name) LIKE
  upper($1)` over a trigram index on `upper(name)`; `strpos` uses no
  index.
- An index serves an `ORDER BY` only with the same `NULLS` placement,
  even on a `NOT NULL` column (`DESC` is nulls first, `ASC` nulls
  last), and a btree's leading column filtered by `= ANY($n)` gives no
  order even for one value. Sort never-null keys with the plain
  direction, write one value as `=`, and build an index for a nullable
  sort key in the query's order (`user_data_resume`, migration 0047).
- The request pool's connections stop a statement after 30 s and a
  transaction idle for 60 s (`Database::connect_with`). Work that runs
  longer on it in one transaction (backups, restores, the Jellyfin
  import) calls `database::lift_request_limits` first; scans use the
  background pool, which has no limits. Tests' pools (`from_pool`) have
  none either, so a test does not show a statement the limit would cut.
- A sort key read from another table is a join (`sort_spec::sort_join`),
  each unique per item: a join that could match twice would list the
  item twice on a page.
- An item loaded with `ItemLists` short of `ALL` (pages of DTOs) has
  empty lists where it skipped them; saving it would delete those rows.
- Migrations: adding a CHECK or foreign key locks the table while every
  row is checked. Add it `NOT VALID`, then `VALIDATE CONSTRAINT` (a
  weaker lock). Changing a column's type rewrites the table.
- Libraries scan at once, and their batches write shared rows
  (`item_values`, `people`): an upsert over shared rows must take them
  in a fixed order (`ORDER BY` the key in the `INSERT ... SELECT`) and
  must not lock rows it leaves alone. `ON CONFLICT DO UPDATE ... WHERE`
  locks the conflicting row even when the `WHERE` is false, and
  `SELECT DISTINCT` hands rows over in hash order, which differs between
  sets of different sizes: two rescans deadlocked on their genres
  (P24.2f; `item_lists::libraries_saved_at_once_share_values_without_deadlocks`
  reproduces it).
- A library's items are found by `top_parent_id`, not `item_ancestors`
  (P24.2b, `ItemQuery::known_libraries`): anything that stores items
  must keep the two in step (an item under a library carries it as
  `top_parent_id`; the library carries itself and is left out of its
  own descendants).
- `array_position($1, id)` to keep a list of ids in order is quadratic:
  half a second for 14k ids. Join `unnest($1) WITH ORDINALITY` and order
  by the position (`item_get.sql`).
- `NOT EXISTS (SELECT 1 FROM libraries ... WHERE id = i.top_parent_id
  ...)` in a query of one library (`i.top_parent_id = $n`) becomes an
  anti join that PostgreSQL expects to drop nearly every row: it then
  planned one row and joined `user_data` by scanning it for each of
  12,000 episodes (latest shows, 3.6 s). The few owned libraries are
  checked with `NOT IN (SELECT ...)`, computed once
  (`ContentRestrictions::push_others_libraries_hidden`).
- A query joining many tables is planned anew on each run (sqlx's
  prepared statements get custom plans for array parameters), and
  PostgreSQL searches the join orders: eight relations took 1.5 to
  2.5 ms, more than the run. One-to-one side tables go in `LEFT JOIN
  LATERAL (... OFFSET 0)`, which fixes the order (`item_get.sql`).

## User data (`UserDataManager`)
- `Likes` is not stored on its own in Jellyfin: it reads `Rating >= 6.5`
  and writing it sets the rating to 10 or 1. An update with both applies
  the like first, so the rating sent wins.
- `GET`/`POST /UserItems/{id}/UserData` use `AssertCanUpdateUser(...,
  restrictUserPreferences: true)`: a non-administrator without
  `EnableUserPreferenceAccess` gets 403 even for their own data.
- A folder's `Played` comes from its items (unplayed, visible,
  non-virtual, not folders) only for series, seasons and plain folders;
  libraries and roots are skipped ("too slow"), albums and artists have
  no played state, and folders never get `PlayedPercentage`. Collections
  and playlists count linked items (P8.7).
- The resume list skips libraries in the user's `LatestItemExcludes`
  unless a parent is given; excluding every library means no limit
  (Jellyfin's empty `AncestorIds`).
- `limit=0` is a count request: the total must come from a count query,
  not from the (empty) page.

## By-name items
- Genres, music genres, studios, people and artists without a library
  folder are real items (as in Jellyfin), created after each full scan
  by `scan::refresh_by_name_items` from the names in use and deleted
  when unused and unlocked. Ids come from `<data>/metadata/<Genre|
  MusicGenre|Studio|artists|People/<letter>>/<name>`
  (`foxden_core::by_name_path`), ignoring case with
  `EnableNormalizedItemByNameIds` on or `EnableCaseSensitiveItemIds` off
  (`config_store::by_name_path_case`, as `GetNewItemIdInternal`; P36.6).
  Existing ones are never rewritten, so an unchanged rescan still writes
  nothing and changing either setting moves no id; an import keeps
  Jellyfin's.
- Music genres are the genres of songs, albums, artists and music
  videos; a name used by both kinds gets both items. An artist name that
  a library artist folder carries (exact name) gets no by-name item.
- `item_values` rows outlive their last link; names "in use" must join
  `item_value_links`.
- By-name items have no ancestors, so library-scoped queries never list
  them; they are reached by kind and by the value filters.
- Names that differ only in case share one by-name item, named by the
  first in byte order (`COLLATE "C"`, as SQLite sorts). Never rely on the
  database's default collation for an order a test or client sees: the
  cloud cluster used C, the laptop's Podman image `en_US.utf8`, which
  puts `crime` before `Crime`.

## Database tests: `#[foxden_test_database::test]`, not `#[sqlx::test]`

`#[sqlx::test]` migrates a new database for every test and draws every
test's connections from one 20-connection pool per test program, with a
30-second acquire timeout. With 16 tests at once the setups queued and
tests failed with `PoolTimedOut` (foxden-server worst: about 23 s a test
that takes 1 s alone). `#[foxden_test_database::test]` on
`async fn name(pool: PgPool)` migrates once into
`foxden_test_template_<migrations hash>` (under an advisory lock), copies it
per test (`CREATE DATABASE ... TEMPLATE`), gives each test its own pool
of 5, and drops the database afterwards, also after a panic. A new
migration makes a new template. A test process marks its template used
(a `COMMENT ON DATABASE` with the server's time: `pg_database` keeps no
times), at most once an hour: the comment waits for the copies being
made, and new copies queue behind it. A template of other migrations is
dropped only after a day without use, since a run on another branch or
worktree against the same server may still be copying it, and a run
whose template went anyway makes it again (`CREATE DATABASE` gives
3D000). Databases of test
processes that died on this machine are dropped the next time a process
starts. foxden-server's tests went from about 90 s to 23 s.

## Backup tests need 5 GB free in the temporary folder

Creating a backup refuses, as Jellyfin does, when the backup folder has
less than 5 GB free; the tests' folders are in the system's temporary
folder. Where that is a small tmpfs, old build output there makes
`backup_routes` and `web_pages::dashboard_backups` fail with 500
("Error processing request"): free space, not a code fault.

## Fixture file times come from the checkout

git keeps no file modification times: in a fresh clone or worktree every
file under `testdata/` carries the checkout's time. The Jellyfin fixture's
database records the times Jellyfin saw, so a scan after the import took
every file for modified, probed it again and refreshed its NFO
(`imported_installation::a_scan_after_the_import_changes_nothing` passed
only in the checkout the fixture was made in). The test now sets the
media files to the recorded times and every other file to the oldest of
them before scanning. A test comparing stored file times with the files
on disk has to do the same.

## Counting SQL statements in tests

`tests/integration/common/query_counter.rs::count_queries` counts sqlx's
`sqlx::query` tracing events. It relies on `#[foxden_test_database::test]`'s
current-thread runtime (a thread-local subscriber); a multi-thread
runtime would miss statements run on other workers. Compare a request
before and after doubling the data, not a page of 1 against a page of
100: batch queries for kinds absent from a small page are skipped, which
is not a per-item query.

## File times and PostgreSQL precision

File systems report nanoseconds; PostgreSQL `timestamptz` keeps
microseconds (sqlx truncates when encoding). The walk truncates entry
times to microseconds, so a time read back from the database compares
equal to a fresh one in Rust (image carry-over needs it). Comparisons in
SQL were never affected.

## JPEG XL builds (ADR 0008)
- foxden-images has three builds: `jxl-rust` (the server's default),
  `jxl-libjxl`, and neither; both features together are a compile error, so
  never use `--all-features`. After changing JPEG XL code run
  `scripts/check-jxl-variants` (clippy and tests of each, the licence
  check of the libjxl build, the release guard below). The workspace
  tests run the Rust backend; only the `jxl-libjxl` run checks that a
  recompressed JPEG comes back bit for bit (libjxl's decoder does it).
- `OutputFormat::Jxl` always exists; `OutputFormat::is_available` says
  whether this build writes it, and `choose` never picks it otherwise.
- `foxden_images::jxl_backend()` describes the build's backend for
  `/foxden/System/About` and the About page. A `jxl-rust` build must offer
  its source (AGPL-3.0 network clause): build it with `FOXDEN_SOURCE_URL`
  set to where the server's source is published. A release build without
  it is a compile error (`foxden-server`'s `main.rs`); a debug build
  compiles, and its About page says that no source address was given.

## Item images (`item_images`)
- Each image has a `source` (`ImageSource`). Scans rebuild only `Folder`
  images; `Embedded` (extracted covers) and `Nfo` images are carried over
  until the file is probed or the NFO is read again, and dropped when
  folder artwork of their kind appears. Code that adds images from a new
  source must give it its own `ImageSource` (and migration value).
- Embedded pictures are extracted only when a file is probed (new or
  changed). An embedded image dropped because folder artwork took its
  kind does not come back when that artwork is deleted, until the media
  file changes (Jellyfin re-runs its extractor on every refresh). A
  metadata refresh with images `FullRefresh` or `ReplaceAllImages`
  reprobes the file and brings it back (P13.1a); a plain scan does not.
- `ReplaceAllImages` drops `Nfo` and `Embedded` images and forces the
  NFO read and the probe that make them again; `Uploaded` images stay
  (ADR 0018), and `Folder` images are rebuilt by every scan anyway.
- An `Nfo` image's path may be a URL (fetched into the cache on first
  request, P9.3), not a file: check before opening it.

## Metadata refreshes (`RefreshScope`)
- A refresh is a library scan with `ScanSettings.refresh` naming the
  refreshed items (each scope's root and every item with it among its
  ancestors). A scan woken only by refreshes scans just the libraries
  holding the refreshed items (the item's `top_parent_id`, or the
  library itself); a refresh of the root, a user root or an item not
  found scans every library. Full scan requests (`request_scan`, the
  interval) always cover every library.
- The library monitor asks for folder scans (`request_folder_scan`):
  the top-level folders of a media folder (series, movie or artist
  folders) that changed are walked, only the stored items at and below
  their paths are loaded, and only those can be removed. A folder
  removed whole is still dropped: the media folder's listing is not
  empty. A change to a media folder itself, or to a file directly in
  one, refreshes the library whole (forcing nothing); a change under no
  watched folder scans all; an inotify overflow (an event with the
  `Rescan` flag and no paths) refreshes every watched library. Folder
  scans apply to movie, music video, TV and music libraries only; the
  other types (mixed, home videos) are scanned whole, as their
  top-level folders are not known to hold their items alone. A folder
  scan of a library that a refresh or full scan of the same run covers
  is dropped for it. The watcher asks for no open or close events
  (`EventKindMask::CORE`): every read of a file would be one.
- Forced NFO reads go through the same merge as a changed NFO
  (`apply_local_metadata`: the NFO's values win, the stored ones fill the
  rest, locked fields stay); only `ReplaceAllMetadata` uses
  `replace_local_metadata`, which starts from the NFO and the path and so
  clears what neither has (still sparing locked fields and locked items).
- Local providers (`LocalMetadataProvider`, foxden-library; registered in
  foxden-providers `MetadataProviders`) run in `LocalMetadataReaderOrder`
  (listed names first, the rest by `order()`, then registration), and
  the first whose `read` returns metadata wins; later ones are not
  merged in (Jellyfin `break`s). A change to any provider's file makes
  the scan read them all again, the first one included.
  `DisabledLocalMetadataReaders` is stored but, as in Jellyfin, unused.
- Under `Default`, Jellyfin's "run all providers" is due when the item
  was never refreshed or `AutomaticRefreshIntervalDays` (> 0) has passed
  since `DateLastRefreshed`; 0 never makes it due.

## Scan concurrency (`ScanCoordinator`, `IoPermits`)
- One scan runs at a time; it scans its libraries side by side, up to
  `ScanConfig.parallelism` (`LibraryScanFanoutConcurrency`, 0 = cores)
  at once, each as its own task, and a library's media folders are
  walked side by side. Every file operation (folder listing, NFO read,
  image read, probe) takes a permit from one `IoPermits` budget of the
  same size, shared by all of them, so more libraries do not mean more
  disk load. A stage must never hold a permit while waiting for
  another: with a shared budget that deadlocks.
- The CPU-bound build and key assignment run in `cpu_bound`
  (`block_in_place` on the server's multi-threaded runtime), so a large
  library does not stall the requests sharing its worker thread; tests
  on a current-thread runtime run them directly.

## Scan removals (`scan_library`, `walk`)
- A scan deletes stored items it no longer finds only when nothing could
  have hidden them: every media folder was listed and is not empty, no
  folder below them failed to list, and no entry's lookup failed
  (`FolderTree::unreadable`; a walk task that panicked counts too). Any
  of those skips every removal of that library for that scan and goes
  into `ScanReport::unreadable_folders`. An entry whose lookup fails with
  anything but "not found" (permission denied, EIO, a stale NFS handle,
  a link it cannot follow) names its folder: it stays in the listing as
  neither a file nor a folder, so without that its item, a whole series
  for a folder, would be deleted. A link whose target is missing, and a
  loop of links (`ELOOP`, `foxden_os::path_errors::is_link_loop`: that
  answer never changes), are broken links (files of no kind) and block
  nothing. An empty media folder is usually a
  share that is not mounted (its mount point stays), and a failed
  listing on a network share is often transient; deleting would lose
  edits, uploaded images and hours of trickplay. Jellyfin also treats
  an empty media folder as inaccessible (`IsLibraryFolderAccessible`).
  A library emptied on purpose keeps its items until it holds a file
  again or is removed.
- A folder scan (the library monitor's) lists only some entries of a
  media folder, so "empty" there means the media folder's whole listing
  (`FolderTree::root_was_empty`), not the entries kept: a series folder
  removed from a media folder that holds others is removed.

## Failed probes (`probe_media`)
- A file is probed again only when its size, write time or sidecar set
  differ from the stored item's. A probe that fails (any error, a
  transient one on a network share included, or a panicked task) puts
  the stored values back (none for a new item), so the next scan tries
  again; recording the walk's values would leave the file without
  streams or run time until it changes. The cost: a file that never
  probes is read again on every scan (header reads only).

## Versions (ADR 0080)
- An item owned by another with no extra type is a version of it
  (`Item::is_version`); there is no column of its own. Anything new
  that owns items (`owner_id`) must set an extra type, or it becomes a
  media source of its owner.
- A version's rows (streams, keyframes, trickplay, chapters) are its
  own item's, so code serving a source looks up the source's id, never
  the requested item's: `EncodingJob::source_item_id`,
  `MediaBatch::source_item`.
- A version has no ratings, tags or user data of its own:
  `item_list::visible_item` checks its owner. A new single-item route
  that skips it lets a blocked user play a version of a blocked movie.

## Metadata editor (`UpdateItem`)
- Jellyfin assigns most fields from the request, so an absent field
  clears them (overview, genres, dates, ratings, preferred language);
  taglines, studios, production locations, locked fields, artists, air
  days and people change only when sent. A null `Name`, `Tags` or
  `ProviderIds` makes Jellyfin fail or store a nameless item: foxden-api
  keeps the stored values. `AspectRatio` and `Video3DFormat` are not
  stored, so they are ignored (and were never sent).
- Edits are saved in the database only. A later scan merges a changed
  NFO over them (the NFO's values win where the field is not locked),
  as Jellyfin does without an NFO saver; lock the field to keep it.
- The cascade to seasons, episodes and album tracks: official rating
  and tags unless locked there, the custom rating always; tags take the
  edit's additions and removals (ordinal), then lose duplicates ignoring
  case. `LockData` changes cascade to every descendant of a folder.
- Children are saved after the edited item, so their parental rating
  scores read its new ratings from the database.

- `MetadataEditor`'s `ExternalIdInfos` are Jellyfin's 19 built-in
  `IExternalId`s (foxden-providers `MetadataProviders::external_ids`); their
  order follows the source paths, Jellyfin's assembly type order
  (inferred, not observed). They only name id fields; nothing is fetched.
- `ContentType` overrides are stored in `ServerConfiguration.ContentTypes`
  keyed by the item's containing folder (a file's directory). The editor
  reads an override only for exactly that folder (Linux: ordinal); the
  POST replaces it ignoring case, as Jellyfin does.
- Scans apply them (P13.5, `build::content_type_override`): a walked
  tree is resolved in parts, each overridden folder and everything below
  it as its type, a media folder inside an override path as that type
  as a whole, the innermost override winning, and the rest as the
  library's type. Jellyfin consults overrides while resolving folder by
  folder, mostly where no type is inherited (mixed libraries); ours apply
  in typed libraries too, which only the API can set. Values that are
  not collection types (case-sensitive) are ignored; types without a
  resolver here (photos, books, ...) leave their folders without items
  (an untyped library resolves as a mixed one, as in Jellyfin). A change
  applies at the next scan.

## Identify and remote images (no remote providers)
- Remote searches bind their body (400 when it does not bind; a missing
  `SearchInfo` is Jellyfin's null dereference, 500) and answer `[]`;
  `RemoteImages` answers no images and no providers. There are no
  remote providers (ADR 0060).
- `RemoteSearch/Apply` sets the result's provider ids (merges never
  erase provider ids, so they survive) and queues a full replace-all
  refresh instead of running it before answering: a refresh is a library
  scan here. Jellyfin skips the local providers when identifying; ours
  still reads the NFO and the path, since nothing remote answers.
- `RemoteImages/Download` really downloads: the URL goes through the
  remote image cache and is stored as an `Uploaded` image under the data
  folder (`image_upload::attach_image`, shared with uploads). A missing
  URL, a failed fetch or a body that is not an image is a 500, as
  Jellyfin's `HttpClient` throws.

## Device profiles (foxden-media)
- Jellyfin's `ContainerHelper` overloads differ on empty values: the
  `string` input one answers an empty input with "only if it is an
  exclusion list" even for an empty profile list; the span one lets an
  empty profile list match everything. Port each call site with the
  overload it uses (`contains_container` / `contains_container_or_empty`),
  and `CodecProfile` codec lists never read `-` as an exclusion
  (`contains_listed`). C# picks the overload by the argument's static
  type: `CodecProfile.ContainsAnyCodec` passes the container as `string?`
  (string overload), `ContainerProfile.ContainsContainer` as a span.
- `StreamBuilder` mutates the `MediaSourceInfo` it is given
  (`TranscodingContainer`, `TranscodingSubProtocol`) and reads those
  fields back; a source fresh from the library has them empty (`http`),
  which makes some branches dead (the HLS codec lists on the audio direct
  stream path). foxden-media returns them as `StreamInfo::source_transcoding`
  instead of mutating.
- `GetTranscodeReasonsFromDirectPlayProfile` reports
  `VideoCodecNotSupported` for an audio file when no profile takes its
  container; foxden-media counts a stream the item lacks as supported.
- `MediaStream.SupportsExternalStream` is computed by `MediaSourceManager`
  for every stream (external, text or PGS), so the subtitle checks that
  read it next to `IsTextSubtitleStream` add nothing; `Score` comes from
  the user's subtitle preferences per request (`MediaSource::subtitle_scores`).
  ffprobe's `dvd_subtitle`/`dvb_subtitle` names count as text in
  `IsTextFormat`; foxden-probe's normaliser renames them `DVDSUB`/`DVBSUB`
  (and `PGSSUB`) as Jellyfin's does, so decisions never see them.
- `BuildVideoItem` assigns `TranscodeReasons` only after the direct play
  block, so the reasons `BuildStreamVideoItem` adds during a direct stream
  are dropped, and its bitrate-limit check there sees none. `BuildStream
  VideoItem` also writes the transcoding channel limit onto the target
  audio stream (later reads in the same build see the capped count; it
  shows in PlaybackInfo), and qualifies the copied track's `audiochannels`
  option with the video codec. foxden-media keeps all three
  (`StreamInfo::capped_source_channels`).
- Condition values parse as .NET does: `int`/`double` with white space,
  signs and (doubles) group separators; enum values by name ignoring case
  or by number. An unparsable value fails the condition; a comparison the
  type has no meaning for is an error (Jellyfin throws).

## Peak bitrate (foxden-probe, ADR 0019)

- `ProbeResult::peak_bitrate`: the highest bitrate over any 5 whole
  seconds (`PEAK_WINDOW_SECONDS`) of the timeline, all video and audio
  bytes counted; `None` for shorter files, other containers and ffprobe
  fallbacks.
- MP4: each sample's size at its decode time (`stts` and `stsz`; edit
  lists ignored, fragmented files give none). Matroska: each cluster's
  bytes spread from its timestamp to the next cluster's; the last runs to
  the segment's duration (else over the previous cluster's span; without
  that a final cluster lands in one second and inflates the peak by half
  on a 30 s file). Clusters of unknown size or without a timestamp among
  their first four children (ffmpeg writes a CRC-32 first) give none.
- Matroska with `Cues` pointing at the first cluster: the sizes come from
  the cue points, without reading the clusters (walking them cost one
  scattered read per cluster, at every scan and every native remux or
  GPU playback start). The bytes from one cued cluster to the next (the
  last to the first known element after it, else the segment's end)
  start at the earliest cue time in that cluster, which is a keyframe's,
  not the cluster's timestamp. With video, ffmpeg and mkvmerge cue only
  keyframes, so one run can span several clusters; a run longer than the
  peak window (5 s) by its cue times would average a burst away, so its
  clusters are walked as above, and the next cued cluster's timestamp
  read. Runs within the window come out as the walk's to within the
  keyframe's offset in its cluster; with cues at every cluster's
  timestamp the buckets are the walk's exactly.
- Checked against ffprobe's packet sizes per second on generated files
  (constant and bursty x264 + AAC, MP4 and Matroska): within 1.3%.
- Times come from the file: a span is spread only up to 48 hours
  (`MAX_SECONDS`), so a bogus or infinite end costs at most that many
  steps instead of hanging the scan.

## Keyframes (foxden-probe, ADR 0019)

- `ProbeResult::keyframes`: the first video track's keyframe times in
  ticks and the file's duration (`foxden_core::KeyframeData`, sorted, no
  duplicates, none outside the file); `None` without a duration (a
  Matroska file written to a pipe has none), for other containers and
  for ffprobe fallbacks.
- Matroska: the `Cues` times for that track (Jellyfin's extractor reads
  only each cue point's first `CueTrackPositions`; every one is read
  here), scaled as Jellyfin does (`time * TimestampScale / 100`). Without
  any, the track's blocks are walked: a `SimpleBlock` with flag 0x80 or a
  `BlockGroup` without `ReferenceBlock` (headers only).
- MP4: `stss` sync samples (every sample without the box) at decode time
  plus the `ctts` offset, moved by the first edit (empty edits before it
  less its `media_time`), as ffmpeg moves packet timestamps. A B-frame
  stream's first keyframe then lands at 0.
  Only `sample_count` (`stsz`) samples are walked, whatever the `stts`
  runs claim, and a count past `track::MAX_SAMPLES` (24 hours at 120
  frames a second) gives no keyframes. The demuxer's sample list stops
  there too, and at `sample_count` whatever the chunk table claims.
- Checked against ffprobe's keyframe packets (`<name>.keyframes.txt`) for
  every video fixture, including irregular keyframes with B-frames and a
  Matroska file whose `Cues` were voided.

## Matroska demuxer (foxden-probe `MatroskaDemuxer`)

- Packet times are ffmpeg's: cluster timestamp divided by
  `TrackTimestampScale`, plus the block's offset, less the codec delay, in
  the stream's time base. Laced frames share the block's duration
  (`BlockDuration`, else `DefaultDuration` times the frame count, divided
  by `TimestampScale` only then), the remainder spread as ffmpeg spreads
  it (`d * (n + 1) / laces - d * n / laces`), and step by it. A block
  that would start before 0 has none.
- A laced block with neither duration (older mkvmerge files with laced
  MP3, AC-3 or AAC): ffmpeg gives only the first frame a time and leaves
  the rest to its parsers. Ours (P35) holds the block, and every packet
  after it, until the track's next block, then spreads the frames evenly
  over the gap, so the queue keeps file order. With no later block (the
  end of the stream, or 64 MiB queued behind it) the span is the codec's
  frame length (AAC 1024 samples, MPEG audio and AC-3 from the frame
  header), else the previous block's per-frame duration; with neither,
  only the first frame has a time. A frame without a time used to end
  the track's packets in every HLS segment (`segment_window::place`).
- A duration the container leaves out stays `None`: ffprobe fills it from
  the codec (AAC, Opus, FLAC frame sizes), which the muxer must do too.
  ffprobe also reports an AC-3 track's last frame at its full 32 ms where
  the block's `BlockDuration` says 16 (the trimmed end); ours is the
  container's.
- ffprobe marks every packet of intra-only codecs (audio, subtitles) as a
  keyframe; ours is the container's flag (`SimpleBlock` 0x80, or a group
  without `ReferenceBlock`).
- Seeking goes to the last cluster starting at or before the time; ffmpeg
  starts clusters every 5 s, not at keyframes, so a reader seeks to the
  keyframe's time and skips the packets before it.
- The demuxer reads the `Cues` once, at its first seek (or cued read),
  not at every seek. Without Cues it keeps the clusters a seek stepped
  over, so a later seek goes on from the last one known instead of
  walking from the first cluster again.
- `SegmentLayout` must follow the SeekHead to `Cues`: ffmpeg and mkvmerge
  write them after the clusters. Until P11.2a it did not, and keyframes
  came from the block walk for every file.
- Of the top-level elements only seek heads and `Tags` repeat: the probe
  reads the first `Chapters` and the first `Attachments` element (the
  first by position; ffmpeg's `matroska_find_level1_elem` takes the
  first it meets, the same unless two lie after the clusters out of
  seek-head order) and ignores later ones, such as the second set of
  chapters a file appended to can carry (P35).
- `BufReader::seek` with `SeekFrom::Start` (or `Current`) always empties
  the buffer, even when the target is inside it; only `seek_relative`
  keeps it. `EbmlReader::read_at` once seeked absolutely for every
  element header, so a block walk made one small read per block,
  scattered over the disk (ADR 0021 notes).

## MP4 demuxer (foxden-probe `Mp4Demuxer`)

- Samples come from the sample tables in decode order, in the track's
  time units, moved by the first edit (empty edits before it less its
  media time, as for keyframes). Samples presenting at or after the edit's
  end are dropped (ffmpeg drops a trailing empty `mov_text` sample so).
- Uncompressed audio whose `stts` is one run of duration 1 is read by
  chunk, 1024 samples a packet (`mov_build_index`'s old chunk path).
- Interleaving follows `mov_find_next_sample` (earliest decode time, but
  file order within a second); with several edited tracks ffprobe's order
  still differs slightly, so the tests compare stream by stream.
- ffprobe reports AC-3 and E-AC-3 last frames at their full length; ours
  keep the container's (trimmed) duration.
- Only the first `stsd` entry and single edit lists are handled;
  fragmented files (`moof`) have no samples here, so the probe answers
  `Unsupported` for a `moov` with an `mvex` and ffprobe reads them (P36.4;
  without ffprobe such a file has no media info).

## Untrusted media (foxden-probe, foxden-audio, sampling)
Every count, size and ratio in a file is the file's word, and a few
bytes can claim billions: the server probes in its own process, so one
crafted file must not cost more than a bounded amount, nor panic or
recurse without limit (a stack overflow aborts the whole server).
- Recursion is bounded (`SimpleTag` nesting at 12, ffmpeg's EBML depth).
- Loops over a table's claimed samples run per run, not per sample
  (`presentation_span`), or stop at `MAX_SAMPLES`; listed samples also
  stop at the end of the file, and the demuxer's lists share one budget
  (no more samples than bytes).
- Lists of children stop at `MAX_CHILDREN` (Matroska, read from the
  file or from memory) or `MAX_FILE_BOXES` (MP4's top level); bytes a
  block grows by (zlib, stripped headers) share `INFLATED_LIMIT`.
- A Matroska child is cut at its parent's end, and a block group's
  children stop at its cluster's: a group claiming more than its cluster
  would otherwise list the clusters after it, once per such group.
- Values that size buffers are clamped: sample rates
  (`Resampler::MAX_RATE`), aspect ratios (16 either way), picture sides
  (`MAX_PICTURE_SIDE`; trickplay thumbnails at most 4:1 tall).
- Arithmetic on file values saturates or is checked: release builds
  wrap silently, test builds panic.

## fMP4 sample entries (foxden-media `VideoSampleEntry`)

- Built from Matroska streams as ffmpeg's mov muxer writes them
  (`mov_write_video_tag`), checked byte for byte against ffmpeg remuxes
  (`<name>.entries.txt`) except `btrt`, whose rates need the whole
  stream. The compressor name is the stream's `ENCODER` tag (31 bytes).
- `hvc1`: ffmpeg rewrites `hvcC` with the VPS/SPS/PPS arrays marked
  complete (bit 7); `dvh1` (Dolby Vision profile 5) keeps the record as
  stored.
- `fiel` for everything but H.264 (and MPEG-4), when the field order is
  known; `colr` (`nclx`) only when primaries, transfer and matrix are all
  known; `pasp` when the sample aspect ratio is.
- `vpcC` is derived: level from the picture size alone (ffmpeg passes no
  frame rate when writing), 4:2:0 counted as collocated (no chroma
  location in the probe), unknown colour codes as 2.
- Dolby Vision: ffmpeg writes `dvcC`/`dvvC` only with `-strict unofficial`
  (Jellyfin passes `-strict -2`) and, in 7.1, not at all for profile 8
  behind `hvc1`; ours keeps it unless the entry is built with
  `DolbyVisionSignal::Drop`.
- Audio (`AudioSampleEntry`): version 0 entries; sample size 16 but for
  FLAC and ALAC (their bit depth); Opus always says 48 kHz; rates above
  65535 Hz are written as 0. `esds` uses ffmpeg's four-byte descriptor
  sizes, the track id as ES id, and the probe's bit rate as average and
  maximum (ffmpeg measures the whole stream, or falls back to the same
  in fragmented files); MP2/MP3 are object type 0x6B above 24 kHz, else
  0x69. `dac3`/`dec3` come from the first packet's frame headers
  (`Ac3Config`; E-AC-3's `bsmod` is 0, and `dec3` has three reserved bits
  before `num_dep_sub`, as jellyfin-ffmpeg writes). `dOps` is the
  `OpusHead` turned big-endian; `dfLa` holds STREAMINFO only; the `alac`
  box wraps the 24-byte config. AAC without `CodecPrivate` is refused.
- Decode times for Matroska video (`decode_times`): the sorted
  presentation times delayed by the reorder depth, which is what ffprobe
  gives (it leaves the first `depth` frames unknown; ours step back by a
  frame duration).

## fMP4 writer (foxden-media `InitSegment`, `MediaSegment`)

- Shaped as ffmpeg's HLS fMP4 muxer: `ftyp` iso5 (512; iso5, iso6, mp41),
  `moov` with empty sample tables and `mvex`/`trex`; media segments are
  `moof` (`mfhd`, per track `tfhd` with default-base-is-moof, `tfdt`
  version 1, `trun` version 1 with data offset, duration, size, flags and
  signed composition offsets) then one `mdat` with the tracks' data in
  order. No `styp`/`sidx`.
- Sample times add up from `tfdt`, so a sample's duration must be the
  difference to the next decode time (Matroska's rounded default
  durations drift: 41 ms frames at 23.976 fps put frames 3 ms early after
  a second); only the last sample takes the container's.
- `tfdt` cannot be negative: B-frame decode times and AAC priming start
  before 0, so every time of a track is shifted up and the track gets an
  edit (`elst` media time = the shift) that takes presentation back to the
  source's times. ffprobe then reads back the source's pts.
- `tests/integration/remux_segments.rs` reads output back with jellyfin-ffmpeg (pts,
  sizes, CRC-32, and decoding every frame); it is skipped when
  jellyfin-ffmpeg is missing (`JELLYFIN_FFMPEG_DIR`).

## Segment cutting (foxden-media `RemuxSource`)

- Every segment request opens the file on its own, so everything that
  must agree between segments is measured from the file's start
  (`TrackTiming`, first 64 packets per track): the shift that keeps decode
  times non-negative (the init's edit), and for Matroska video the
  reorder depth and frame step used to guess decode times.
- Bounds are in ticks, compared with each packet's pts converted exactly
  as stored keyframes were (truncating), so a keyframe plan's boundary
  equals its keyframe's time. Video runs from the first keyframe at or
  after the start to the first at or after the end (a segment without one
  has no video); other tracks go by pts in [start, end). Reading starts
  one second before the start (seek to the cluster or sync sample before
  it) so audio just after the cut is found.
- One packet past the end is read per track: its decode time gives the
  last sample's duration, and for Matroska video its pts joins the guess
  so the next segment's first decode times continue exactly (closed
  GOPs, constant frame rate).
- A segment's window is read whole into memory (`read_window`), so its
  length bounds the memory of a request: the request's `SegmentLength`
  is clamped into `hls_variant::SEGMENT_LENGTHS` (1 to 30 s) in
  `HlsVariant::segment_length_seconds`, the one place every playlist and
  segment takes it from. A keyframe plan still follows the source: a
  file with keyframes minutes apart makes segments that long.

## MPEG-TS segments (foxden-media `TsPackager`, `TsWriter`)

- Laid out as ffmpeg's HLS mpegts output: PAT, PMT on PID 0x1000 (with
  ISO 639 language descriptors), streams from PID 0x100, one PES per
  frame (video PES without a length), PCR on the video PID (else the
  first track) with each PES, random access flag on keyframes; no SDT.
- Times are the source's at 90 kHz plus 1.4 s (126000), which is what
  ffmpeg's segments carry with Jellyfin's `-copyts`; B-frame decode times
  and AAC priming before 0 stay positive.
- Segments are made on their own, so continuity counters cannot follow
  the previous segment's packets: PAT and PMT counters are `segment % 16`
  (one of each per segment, so they do continue), and each stream's first
  packet in a segment sets the discontinuity indicator. ffmpeg reads the
  concatenated segments without continuity warnings.
- H.264/HEVC samples become Annex B with an access unit delimiter first
  and the parameter sets from `avcC`/`hvcC` before each keyframe; AAC
  gets ADTS headers (HE-AAC written as its LC core); AC-3 (0x81),
  E-AC-3 (0x87) and MP2/MP3 (0x03) go as they are. Opus, FLAC, ALAC, AV1
  and VP9 are refused (`RemuxError::UnsupportedCodec`).
- `ffmpeg -f null` warns about non-monotonic dts for these clips; it does
  the same for the sources and ffmpeg's own segments (a frame rate
  artefact of the null muxer), so the tests decode with ffprobe.

## Encoding job state (foxden-media `EncodingJob`, `stream_copy`)

- `EncodingRequest` holds every `BaseEncodingJobOptions`,
  `StreamingRequestDto`, `VideoRequestDto` and HLS field with the
  controllers' defaults; stream options (`h264-profile`, `level`,
  `audiochannels`, ...) are looked up ignoring case, the codec-qualified
  name first. Request values win over options except for audio channels,
  where the codec option comes first (`GetRequestedAudioChannels`).
- `CanStreamCopyVideo` refuses a copy when the request has a video bit
  rate (clients always send one) and the stream's `bit_rate` is unknown.
  A source described by hand (remote channels) must set the streams'
  bit rates, or every playback is encoded again.
- A copied video's master playlist names its codec by the source's
  profile and level (`GetPlaylistVideoCodecs`); with no level it names
  none, `CODECS` lists only the audio, and players (hls.js) play sound
  alone. A source described by hand must set them: `CodecDetails` reads
  them from an RFC 6381 codec string (`avc1.64002A`: High, level 42).
- `CanStreamCopyVideo` cases that need dynamic HDR metadata removed
  (Dolby Vision with an enhancement layer for HDR10 clients, HDR10+ for
  Dolby Vision clients, broken Dolby Vision configurations) are refused:
  the native remuxer does not strip RPUs or HDR10+ SEI. Jellyfin copies
  them with ffmpeg bitstream filters.
- Every supported audio codec counts as encodable
  (`CanEncodeToAudioCodec`), and the transcode-only channel limits of
  `GetNumAudioChannelsParam` (encoder limits, 5 and 7 channels) wait for
  Phase 12's encoders.
- The requested codec lists are reordered as Jellyfin does before one
  is taken: DTS and TrueHD last for six channels or more, AC-3 and
  E-AC-3 last below; HEVC and AV1 last unless their encoding is allowed.
  The audio codec is then the first that can be encoded
  (`AssumedEncoders`; `dts` and `eac3` cannot, by name, as in Jellyfin),
  else the first; the video codec is the first.
- For video requests, audio that is not copied but would be encoded to
  its own codec goes to the first requested codec that is neither
  lossless nor unencodable (`AssumedEncoders`), as `GetStreamingState`'s
  last step (P35): 6-channel FLAC asked for as `flac,aac` with 2 channels
  becomes AAC. Channels and bit rate are worked out again for that
  codec (Jellyfin keeps the lossless source rate), and with no such
  codec the first stays (Jellyfin's would be null).

## HLS master playlist (foxden-media `MasterPlaylist`, foxden-api `dynamic_hls_routes`)

- `MimeTypes.GetMimeType("x.m3u8")` is `application/vnd.apple.mpegurl`:
  Jellyfin's own table maps `application/x-mpegURL` to `.m3u8` only for
  the reverse lookup. Don't "fix" the playlist type.
- The variant query keeps `AudioCodec=copy` for copies; that is what
  keeps `main.m3u8` copying (its output codec starts as the request's
  "copy"), not a bug to undo.
- Codec levels go into `CODECS` as stored (HEVC `L153` is level 5.1,
  H.264 `41` is `29` in hex); a level that is not a whole number gives no
  video codec string at all, as `int.TryParse` of the printed double.
- The `UrlEncoder.Default` safe set (`-._~!$()*,;@` besides letters and
  digits) comes from the comment in .NET's `DefaultUrlEncoder`, not from a
  captured request; check it against a real Jellyfin playlist when one is
  at hand.
- The level 5.0 entry replaces the `CODECS` field in the whole first
  entry text, as Jellyfin's `ReplacePlaylistCodecsField` does.
- Transcodes need their video codec in `CODECS` too (fixed in P15.9d;
  until then only copies had it): Chrome's and Safari's native HLS trust
  the field, and with only `mp4a.40.2` they play the sound with no
  picture (`videoWidth` 0, no error). Our MSE loader reads the init
  segment and hid the gap. A browser check of playback should look at
  `videoWidth`, not only `currentTime`.

## HLS segments (foxden-api `hls_segment`, `HlsJobs`)

- A route segment holding two parameters (`{segmentId}.{container}`)
  cannot be mounted in axum as written: `ApiRoute::mount_path` mounts it
  as one parameter named `segmentId.container`; split it with
  `api_route::dotted_parameter`. The route table keeps the spec's path.
- The playlist and the segments must be cut by the same plan: both come
  from `HlsVariant` with the stored keyframes and the request's segment
  length and `User-Agent`. A client that changes either between the
  playlist and its segments gets segments that do not line up (Jellyfin
  has the same dependency through ffmpeg's arguments).
- Remux segment work runs on a blocking thread under the playback's
  slot lock; never hold that lock on an async thread. A GPU playback's
  slot only holds its `GpuSegmentLanes`: the request takes it under the
  lock, then awaits its segment with the lock released (ADR 0078).

## Subtitle parsing (foxden-media `subtitles`)

- The libse loaders are ported line by line from SubtitleEdit 4.0.12
  (`git clone --branch 4.0.12 https://github.com/SubtitleEdit/subtitleedit`,
  `src/libse`); keep their quirks (the frames guess, repairs of time code
  lines, numbers in text that look like the next cue) and check changes
  against that source, not against what SRT "should" be.
- Floating point decides some values: 12 frames at 23.976 fps is
  500.49999… ms, so `Math.Round(..., AwayFromZero)` gives 500, not 501.
- Indexes into time code lines (`line[29]`) count UTF-16 units in C#; the
  port counts chars, which differs only for astral characters, and such
  lines never pass the time code check.

## External subtitle and audio files (foxden-naming `external_path_parser`)

- Jellyfin's own reading of sidecar names (`ExternalPathParser`) decides
  the external streams' fields; foxden-naming's `SubtitleSidecar` is the *arr
  naming and is not used for them. Tokens are read from the end: default
  and forced flags match anywhere in a token (`.defaulted` counts), the
  hearing-impaired flags (`cc`, `hi`, `sdh`) only whole; `hi` is Hindi
  unless another language follows it; the first language found from the
  end wins and the rest becomes the title (`.title.en.fr` → title
  `title.en`, language French).
- A language is a culture's name when it has a `-`, else its first
  three-letter code: 639-2/T, so French is `fra` (Jellyfin's test mocks
  `fre` first).
- Jellyfin 10.11 numbers external streams before the file's own: an
  embedded stream's `Index` is its ffprobe index only when there are no
  sidecars. Anything that opens a file by stream must go through
  `foxden_media::file_position::file_position` (`FindIndex`: the position
  among streams with the same `path`): the remux does, and the subtitle
  cache names tracks by file position (the scan's probe index), not by
  `Index` as Jellyfin's cache does.
- Scans find sidecars in the video's folder and its internal metadata
  folder (`<data>/metadata/library/<id[..2]>/<id>`), subtitles then
  external audio, and probe them with the video. The matched paths are
  kept in `item_files.sidecar_files`: another set makes the video's
  streams change (`ProbeProvider.HasChanged`). An unchanged video (same
  size and write time) is not probed again for it: only its sidecars
  are, and its stored streams are numbered after them as a whole probe
  would number them (`probing::renumbered`: after earlier sidecars the
  stored numbers less the old sidecar count; after none, by position,
  only when the library keeps every embedded subtitle). When those do
  not tell the numbers (all sidecars gone, or none before and embedded
  subtitles filtered), the video is probed whole. We store the matched
  set, not the probed one as Jellyfin's `SubtitleFiles` does, so a
  sidecar that fails to probe does not make every scan probe it. An edited
  sidecar with the same name is not noticed (Jellyfin neither).
  The video's folder's files come from the scan's walk
  (`ProbeOptions::walked`, regular files and links to them only:
  `ScannedEntry::is_file`), so a library folder is listed once per scan;
  metadata folders, folders the walk skipped and one-item refreshes are
  read from disk.
- `.mks` sidecar tracks are cached in a folder of their own
  (`md5_guid(source id + .mks path)`): their file positions would clash
  with the video's own tracks in the source's folder.
- Hidden sidecars (ADR 0023) live in `item_files.hidden_sidecars`;
  scans carry them over (`carry_over`) and drop them from the sidecar
  candidates before matching, so an unchanged video with a hidden sidecar
  stays unchanged.
- Only a single-stream sidecar takes the flags from its name; every one
  takes the name's title and language when its probe has none
  (`MergeMetadata`).
- ffprobe reads sidecars by content, not extension: an `.ssa` is `ass`,
  WebVTT in an `.srt` is `webvtt`, MicroDVD needs three `{a}{b}` lines
  (fewer fail to probe and Jellyfin skips the file). `probe_sidecar`
  follows that; its samples are in `testdata/subtitles/sidecars`.
- Jellyfin sorts each folder's listing with the current culture
  (`List<string>.Sort()`); P11.5c2b sorts ordinally ignoring case,
  which can only number sidecars differently.

## Subtitle extraction (foxden-media `subtitle_extraction`)

- Compare with ffmpeg run as Jellyfin runs it (no `-copyts`):
  `scripts/gen-subtitle-oracles.sh`. Running `ffmpeg -copyts` or
  `-c:s copy` per track by hand gives other times.
- ffprobe leaves the start and duration of these Matroska text tracks to
  the file (`TIMING_GAPS` in foxden-probe's fixture test); the extraction
  uses the format start time, which matches.
- The ASS oracle files are ffmpeg's output before `SetAssFont`; the test
  applies it to them.
- The `-c:s srt` conversions (`text`, `webvtt`, `mov_text`;
  `SrtConversion`) go decoder → ASS dialogue line → `ass_split` → `srt`
  encoder, and each stage changes the text: the dialogue's `Text` field is
  read back without leading spaces and only up to the first `\r`/`\n`;
  events that are not valid UTF-8 (or hold U+FFFE) are dropped; an
  unclosed `{` block ends the event with its tags left open; a style that
  is not ffmpeg's default (font Arial, size 16, white, bottom centre)
  wraps every run between override blocks in its own `<font>`/`<b>`/...
  tags. Packet times are the decoder's: `pts` in microseconds, the
  duration in whole milliseconds (zero when the packet has none), both
  rounded to the muxer's milliseconds; converted tracks are not gated on
  key packets.
- The `srt` muxer clamps a start earlier than the previous one up to it
  (ffmpeg's non-monotonic DTS fix-up; the end moves with it).
- Matroska WebVTT blocks hold `identifier\nsettings\ntext`
  (`matroska_parse_webvtt`): the decoder sees only the text, with
  trailing line breaks cut; a block without both lines or without text is
  dropped. WebVTT from other containers reaches the decoder as is.
- `mov_text` extradata is the `tx3g` sample entry without its first 16
  bytes; its default style (font, size, colours, bold/italic/underline,
  alignment) becomes the encoder's Default style, so a non-default
  header puts `<font face=... size=... color=...>` around every run
  (`styled_subs.mp4`).
- The subtitle cache lives under Jellyfin's `DataPath`
  (`ServerPaths::internal_data_dir()`, `<data_dir>/data`), not
  `data_dir`: `<DataPath>/subtitles/<id[..2]>/<id>/<index>.<ext>`.
  Jellyfin treats an empty cached file as missing and extracts again;
  ours trusts the `source.txt` record instead (`SubtitleCache`).
- ffprobe reports a PGS track's width and height from its first
  presentation segment (it keeps reading until a PGS stream has a size);
  the Matroska probe takes them from the track's first block when the
  first-block scan reaches it (`pgs_size`).
- Scans never extract image tracks; `PlaybackInfo` does, and the cache
  record's `images` line says so (`is_current(source, images)`).
- Subtitle requests and the scan's hook share `SubtitleExtractions`, one
  extraction per media source at a time; the cache's temporary files are
  named per write, so even two processes never mix their output.
- matchit allows one parameter name per position: rows whose paths differ
  only in names (`.../RemoteSearch/Subtitles/{language}` GET and
  `{subtitleId}` POST) are mounted under the first row's names
  (`api_router::router_from`), so their handlers must read parameters by
  position, never by name.
- `ConfigStore::encoding()` reads `encoding.toml` when present and never
  writes it: the DTO's defaults are not Jellyfin's `EncodingOptions`
  defaults, which Phase 12 sets.
- Case-insensitive routing (`RoutePaths`, applied in foxden-server's request
  rewrite, not in foxden-api's router or its tests) handles segments with a
  literal start and a parameter (`Stream.{routeFormat}`,
  `stream.{container}`): the HLS subtitle playlist's relative
  `stream.vtt` URLs depend on it. foxden-api tests check the rewrite with
  `foxden_api::api_route_paths().canonicalize(...)`.
- `select_streams` on the demuxers drops the other streams' queued
  packets too; Matroska still reads each skipped block's header (its
  track number is inside the block), so a filtered pass costs a small
  read per block, not none.

## Media backends (foxden-media `backend_chain`, P12.1)

- Every HLS job goes through `AppState::backends().select(job)` (foxden-api
  `stream_routes::choose_backend`): the native remux first, ffmpeg last
  unless `transcoding.toml` says `FallbackPolicy = "Fail"`. Each decline
  is logged at debug with its reason, so "why ffmpeg?" is answerable.
- An unknown `FallbackPolicy` counts as `Ffmpeg`: no typo turns the
  fallback off (docs/architecture.md section 1).
- Progressive stream requests (`/Videos/{id}/stream` without `static`)
  never remux natively; they wait for the ffmpeg runner (P12.2).
- ffmpeg is found once at startup (`AppState::find_ffmpeg`, foxden-media
  `FfmpegBinary::find`): the first configured source is the only one
  tried, as in Jellyfin. foxden-api tests start with a pretend ffmpeg
  (`common::with_ffmpeg_found`); `common::fixture_without_ffmpeg` is the
  server that found none.
- PlaybackInfo reads its own `TranscodingUrl` back into an encoding job
  and asks the chain (`transcode_backend::refuse_unservable`); a source
  no backend serves gets `SupportsTranscoding = false` and no URL, as for
  a user without transcoding rights; no `ErrorCode` is set (Jellyfin sets
  none there either).


## ffmpeg jobs (foxden-media `TranscodeManager`, P12.2)

- `AppState::media.transcodes` holds every ffmpeg job; `start` returns once the
  output (or `wait_for`) exists, with one active request counted for the
  caller, who must call `end_request` when its response is done, or the
  kill timer never starts for that job.
- A job with a play session is kept alive only by pings (playback start
  and progress reports, `/Sessions/Playing/Ping`): an HLS job dies 60 s
  after the last one even while segment requests run, as in Jellyfin.
  Progressive check-ins only move a timer that `end_request` started.
- `DELETE /Videos/ActiveEncodings` answers once ffmpeg has quit; its
  files go 1.5 s later on their own task (`JobFiles::DeleteLater`), as
  in Jellyfin, which does not await the kill. Tests wait for them.
- Stopping writes `q` and waits up to 5 s; ffmpeg takes a noticeable
  while (about half a second for a live x264 test pattern) to quit. Tests
  of timer behaviour assert on the registry (`job_for_session`), which
  changes at once, not on `has_exited`.
- `/Sessions/Playing/Stopped` waits for the kill and the file deletion
  (1.5 s delay) before answering, as Jellyfin does (`DELETE
  /Videos/ActiveEncodings` does not, above). HLS deletion removes every
  file in the playlist's folder whose path contains the playlist's name,
  so job output names must not be prefixes of each other's (they are the
  MD5 of the media path, user agent, device and play session, as
  Jellyfin's `GetOutputFilePath`: one fixed length).
- The progress parser is `JobLogger`'s: tokens split on single spaces, so
  ffmpeg's padded `size=     256KiB` and `bitrate=   0.0kbits/s` are never
  read (Jellyfin reads them only when unpadded), and the bit rate is
  `ceil(kbits × 1024)` in single precision.
- The transcode folder (`TranscodingTempPath`, else `<cache>/transcodes`)
  is emptied of files at startup (`AppState::empty_transcode_folder`),
  without following symbolic links. A folder over a library folder or
  holding one of the server's own folders is refused when saved (400)
  and never emptied (`transcode_folder::problems`): it would lose them.
- `tokio::sync::watch::Ref` is not `Send`: in a `select!` branch whose
  body awaits, wrap `wait_for` in an `async` block that drops it.
- Throttling (`TranscodingThrottler`) and segment cleaning
  (`SegmentCleaner`) start only when `JobStart::pacing` asks
  (`JobPacing::for_stream`: Jellyfin's input, length and job type rules)
  and, for the throttler, when ffmpeg has pause keys
  (`FfmpegBinary::pause_keys`: `p`/`u` when its runtime key help lists
  `p`, else `c`/newline up to 6.1). Both read `encoding.toml` on every
  tick; they need the download position, which the segment routes record
  with `TranscodingJob::set_download_position` (progressive streams:
  `record_bytes_downloaded`).
- `encoding.toml` keys that are missing take Jellyfin's defaults
  (`EncodingSettings::pacing`: throttling and segment deletion off, a
  180 s throttle delay, a 720 s segment keep); the minimums (60 s, 20 s)
  still apply.
- At full speed ffmpeg's `time=` reports trail its output by hundreds of
  seconds of a tiny test pattern, and a 600 s source can finish before a
  pause lands. Throttle tests use a long source and count segment files.
- `speed=` (read for ADR 0025, not by Jellyfin) is padded like the
  other fields (`speed= 2.5x`, `speed=N/A` at first) and is the average
  since ffmpeg started: it includes start-up and every throttle pause.
  The learned sample is the last report before the first pause, once
  10 s of output exist. A job reading a stream or live source is not
  learned from (its input can be slower than the encoder).
- The runtime key check writes `?q` (Jellyfin writes `?` and lets a null
  encode run out, several seconds at startup).

## ffmpeg arguments (foxden-media `audio_arguments`, `video_arguments`, `command_line`, P12.3)

- Arguments are lists of words (`Vec<String>`), never one string to
  split: Jellyfin's `-af "…"` quotes become one word without quotes.
- `EncodingJob::transcoding` (HLS or progressive) changes the output
  channels: HLS allows only 1, 2, 6 or 8 (5 → 6, 7 → 8, 3 and 4 → 2), and
  every encode is held to its encoder's limit (lame 2, AC-3 and DTS 6,
  others 8), judged by the requested codec before copies are decided.
- The downmix filter is looked up by the stored channel layout, which
  already lacks ffprobe's `(side)` suffix (as Jellyfin stores it), so
  `5.1(side)` tracks find the 5.1 filter. With a filter, `-ac` is left
  out (the filter mixes); without one, `-ac 2` lets ffmpeg mix.
- Audio-only HLS gets `-ac 2` and no downmix filter, as in Jellyfin.
- `EncodingOptions` read from `encoding.toml` with missing keys default
  to 0/false (generated `Default`): a missing `DownMixAudioBoost` would
  be `volume=0`, silence. The settings that reach `AudioEncodingSettings`
  must take Jellyfin's defaults (boost 2, VBR off) and Dave750 (ADR 0011)
  for missing keys.
- ffmpeg's `pan` accepts input channels that do not exist and still
  writes stereo; `tests/integration/audio_arguments.rs` checks the mixed levels
  against the formulas, not just the channel count.
- Burnt-in text subtitles of progressive streams that do not copy
  timestamps shift the audio with `asetpts` (`EncodingJob::
  subtitle_shift_seconds`); progressive MP4-family audio gets
  `-movflags empty_moov+delay_moov`, as Jellyfin's command lines.
- Video encodes have their size ceilings lowered to the bit rate
  (`EncodingJob::limit_resolution`, Jellyfin's `ResolutionNormalizer`),
  which changes `output_size` and so the master playlist's
  `RESOLUTION` for transcodes. Fixed `width`/`height` never reach the
  scale filter: `EnforceResolutionLimit` made them ceilings.
- Without a requested video bit rate the output bit rate is 0, as in
  Jellyfin: `-maxrate 0` and a 416-wide ceiling. Real clients always send
  one.
- For libx264 Jellyfin turns every profile containing "high" into
  `high`, High 10 included, and constrained baseline into `baseline`.
- Keyframes: x264 gets `-force_key_frames expr:gte(t,n_forced*N)` and
  `-sc_threshold 0` (no GOP); the GOP length uses the source's real frame
  rate times the segment length in single precision (SVT-AV1 only).
- The scale expressions keep their `\,` escapes: the filtergraph needs
  them and no shell sees the words.
- Whole command lines (`CommandLine`): HLS keeps source timestamps
  (`-copyts`), and `-max_delay 5000000` makes the MPEG-TS muxer add 10 s,
  so a TS segment seeked to 12 s starts at 22 s, exactly as Jellyfin's
  do. fMP4 segments carry no such offset.
- `-force_key_frames expr:gte(t,n_forced*N)` sees source times under
  `-copyts`: after a seek it forces keyframes on the first frames until
  `n_forced*N` passes the seek point. Harmless (a short burst of I
  frames), and Jellyfin's behaviour.
- HLS command lines ignore `BreakOnNonKeyFrames` (Jellyfin resets it), so
  no `-copypriorss` and `-noaccurate_seek` follows fMP4 alone.
- `-ss` takes total hours (Jellyfin's `hh` wraps after a day).
- `TranscodeSettings` carries `FFmpeg:analyzeduration` (200M) and
  `FFmpeg:probesize` (1G), Jellyfin's startup-configuration defaults;
  disc folders (`VideoType` DVD/Blu-ray concat inputs) are not built yet.
- Not yet: 3D frame packing scale filters.
- A person's id is worked out from their name (`foxden_core::person_id`,
  the metadata path relative to the data folder, lowercased while
  `EnableNormalizedItemByNameIds` is on or `EnableCaseSensitiveItemIds`
  off), but only for a new name: a
  known name keeps the id it was stored with (`people.name` is unique).
  Saving credits maps each name to its stored id, and the person
  lists, `/Persons/{name}` and the `Person` items the by-name refresh
  makes read the stored ids, so changing the setting (or importing ids
  another way) changes no one's id. Code that needs a person's id from
  a name asks `ItemRepository::person_id` first.
- Flaky under load (seen 2026-12-15): foxden-api's
  `playback_report_routes::playback_moves_on_between_reports` (the
  paused position read after a fixed 1.3 s sleep) and
  `rustpiped_sync::opened_videos_show_their_detail` (the opened video's
  detail not yet fetched) failed once in the full checks; both pass
  alone. So did foxden-media's
  `transcode_manager::a_finished_encode_teaches_its_speed` (a 10 s wait
  for ffmpeg) beside a busy server on 2026-12-16.
- Flaky under load (seen 2026-12-16): foxden-api's
  `hls_transcodes::a_transcoding_session_shows_its_transcode` found no
  `TranscodingInfo` once in the full checks (the progress report
  likely judged the play direct: `checked_play_method` found no job of
  the play session, perhaps already gone after the short clip's three
  segments); it passes alone.
- foxden-api's `query_counts` counts the `sqlx::query` events of a
  thread-local subscriber on the current-thread test runtime, which
  also sees background tasks polled while the request waits (the
  picture queue and image refreshes of new items). It counts only
  events inside the request's span (`common::query_counter`); counting
  them all made the counts depend on timing (fixed 2026-12-15). Three
  times, in the full checks, a request counted 0 statements: while a
  single dispatcher is registered, tracing-core computes a new
  callsite's interest from the registering thread's default subscriber
  alone (`Dispatchers::rebuilder`, `has_just_one`), so a sqlx callsite
  another test's thread reached first during a counted request was
  cached as "never". `count_queries` keeps a do-nothing dispatcher
  registered for the whole run, so every registration asks all of them
  (2026-12-16); rebuilding the interest cache, tried first, did not
  cover registrations during the request.
- Flaky under load (seen 2026-12-15): foxden-media's
  `transcode_manager::a_finished_encode_teaches_its_speed` found the
  learned speed not yet kept on disk once in the full checks; it
  passes alone.
- Flaky under load (seen 2026-12-09): foxden-api's
  `progressive_transcodes::adaptive_presets_start_slower_and_learn`
  waits 5 s for the encoder speed to be learned and failed once while
  GPU and ffmpeg tests ran alongside the full checks; it passes alone.
- ffmpeg's output of `[0:v][0:s]overlay` stops soon after the
  subtitle track's last event, before the video ends, even with
  `eof_action=pass`; oracle tests compare the frames it gives.
- `-fix_sub_duration` holds each subtitle until the next one arrives,
  so the last subtitle of a converted track is dropped; tests end their
  scripts with an extra clear.
- The ffmpeg CLI starts every input at its own first time: a `.sup`
  whose first display set is at 0.5 s shows it at 0 s against a lavfi
  source. Tests start such files with an empty display set at 0.
- Flaky (seen 2026-12-08): foxden-api's `burn_in::picture_subtitles_are_burnt_in`
  fails in a full `cargo test --workspace` run on the 2-core container
  (the sidecar's second event drawn two frames, 1/6 s, earlier than the
  embedded track's) but passes in foxden-api's own test program. Suspect an
  HLS restart with `-ss` under load treating the sidecar PGS input's
  times differently from the embedded one; not yet looked into.
- Text subtitle burn-in (P12.4b2): `subtitles=f='<file>'[:charenc=<set>]:fontsdir='<folder>'`
  goes last in the `-vf` chain. foxden-api `burn_in_files::prepare` runs
  before every ffmpeg start (HLS restarts too): it extracts the media's
  attachments natively (`attachment_extraction`, Matroska only, images
  left out, leaf names only; failures are logged, where Jellyfin fails
  the playback) into `<DataPath>/attachments/<2>/<id>`, and finds the
  subtitle file: the cache track (`<n>.ass` or `<n>.srt`, brought up to
  date first) for embedded tracks and `.mks` sidecars, the sidecar
  itself otherwise. `charenc` only for sidecars that name a language,
  from chardetng with WHATWG names iconv accepts (ADR 0022 notes).
- Paths in `subtitles=` are one word, not a shell string: Jellyfin's
  `EscapeSubtitleFilterPath` escaping (`/`, `\:`, `'\\\''`) is kept but its
  `\"` for double quotes is not (that was for its own command-line
  quoting). Progressive streams that do not copy timestamps shift the
  subtitles (`,setpts=PTS -<s>/TB`) and the audio (`asetpts=PTS-<s>/TB`)
  by the start, rounded half to even.
- Picture subtitle burn-in (P12.4b1, `EncodingJob::burnt_picture_subtitle`:
  `SubtitleMethod=Encode`, or `AlwaysBurnInSubtitleWhenTranscoding` with
  the video encoded): the video filters become
  `-filter_complex [<0|1>:<sub>]<scaling>[sub];[0:<video>]<main>[main];[main][sub]overlay=eof_action=pass:repeatlast=0`,
  the video's own map is dropped (`-map -0:<video>` before `-codec:v:0`),
  and `-canvas_size WxH` (not for DVB subtitles) goes before the main
  input. A sidecar is a second input (`-i file:<path>`, a VobSub `.sub`
  read through its `.idx`), mapped `-map 1:<n> -sn`, which moves
  external audio to input 2. Stream numbers are positions within their
  own file (`file_position`), so a sidecar numbered 0 does not shift the
  file's. Without a known output size Jellyfin returns no video filters
  at all; so do we.
- Encodes of the same input are not byte-identical run to run (x264
  threads), so tests find burnt-in pictures by PSNR against a plain
  encode, not by frame checksums.
- With 14 or more cores, ffmpeg's automatic decoder threads (cores + 1,
  at most 16) lag a 24-frame clip so far behind the demuxer that, after
  the subtitle stream ends, the last PGS picture stays on every later
  frame. Tests on short clips judge frames up to just after the last
  event only. Tests asserting `-threads` must derive it from
  `foxden_media::cpu_cores`, not from the machine they were written on.
- Software tone mapping (`IsSwTonemapAvailable`, P12.4a) does not look at
  `EnableTonemapping` (that switch is for hardware): every software
  encode of an HDR source of 10 bits or more is tone mapped when the
  ffmpeg found lists `tonemapx` (`FfmpegBinary::tonemapx_supported`,
  from `ffmpeg -filters`). The chain is `setparams` with the source's
  HDR properties, deinterlace, scale, then `tonemapx` to BT.709 in
  yuv420p instead of `format=yuv420p`. `TonemappingParam` is left out
  when 0 and `TonemappingRange` when `auto`; numbers print as .NET
  prints doubles (100, 0.5). Missing `encoding.toml` keys take Jellyfin's
  defaults (bt2390, peak 100).
  The GPU pipeline tone maps HDR with the same settings and does not
  read the switch either (Jellyfin's default leaves it off, so gating
  the GPU on it would move every HDR transcode to the CPU). The web
  dashboard therefore leaves `EnableTonemapping` out, as jellyfin-web
  does while no hardware acceleration is chosen; the API keeps it.
- Video copies that must drop Dolby Vision or HDR10+ metadata for the
  client (`HdrMetadataRemoval`, P12.3b2) are allowed only when the ffmpeg
  found has the filter options (`BitstreamOptions`, probed with
  `ffmpeg -h bsf=<filter>` at startup; jellyfin-ffmpeg 7 has all five),
  and the native remuxer declines them. Jellyfin applies the removal
  only together with Annex B (HLS, MPEG-TS progressive); we apply it to
  every copy that needs it (progressive MP4 and Matroska too), since the
  copy decision counted on it.
- Range types come from the `<codec>-rangetype` stream option
  (`hevc-rangetype=SDR,HDR10,DOVI`), as Jellyfin's transcoding URLs carry
  them. A Dolby Vision copy for a client listing `DOVI` is tagged `dvh1`
  (`hvc1` for profile 8.4, `dav1` for AV1) with `-strict -2`; others are
  tagged `hvc1`.
- ffmpeg's muxers drop the Dolby Vision record of the synthetic
  `hevc_dovi_*` fixtures (no RPU in the stream) on any stream copy, so
  tests check tags and command lines, not the record in the output; a
  test source with the record is made with `scripts/add-dovi-record.py`.

## HLS through ffmpeg (foxden-api `hls_transcode`, P12.3a4)

- Master and variant playlists are the same for both backends; only the
  segment route branches (`hls_segment::segment` → `hls_transcode` when
  the chain picks ffmpeg). A transcode's master answers 200 as soon as an
  ffmpeg was found; the segment then answers 500 if ffmpeg cannot start.
- A playback's files are `<transcode folder>/<md5 of path, user agent,
  device, play session>.m3u8` and `<md5><n>.<ext>`; the fMP4 header is
  `<md5>-1.mp4`. Requesting the header (segment -1) starts ffmpeg at 0 and
  waits until segment 0 is complete too (Jellyfin's wait for "the next
  segment").
- Restart rules (`GetDynamicSegment`): no running job, a segment behind
  the newest file, or more than `24 / SegmentLength` segments ahead. A
  restart stops the session's jobs keeping their files, deletes the
  newest (half-written) segment and starts at `runtimeTicks` with
  `-start_number`.
- A served segment ends its request when the response body is dropped
  (`file_response::physical_file_keeping` holds a guard): the download
  position moves to the segment's end and `end_request` may arm the kill
  timer. Do not end requests before the body is sent.
- `encoding.toml` is read per job through `EncodingSettings` (missing
  keys take Jellyfin's defaults and Dave750); the pacing source reads it
  on every tick. `ConfigStore` keeps the file's last reading (its keys as
  a TOML table) and reads it again only after `save_named("encoding")`
  or when the file's modification time or length changes, so an edit by
  hand while the server runs is still seen at the next use; a use costs
  one `stat`.
- Test fixtures: `common::fixture` has a "found" ffmpeg at a path that
  does not exist, so nothing depends on the ffmpeg 6.1 that happens to be
  on this container's `$PATH`; `fixture_with_real_ffmpeg` uses
  jellyfin-ffmpeg with 1.5 s ping timeouts.
- `live.m3u8` starts an ffmpeg event playlist (superfast,
  `-hls_base_url hls/<stem>/`) at the same output path, waits for
  `MinSegments` (3, or 2 for segments of 10 s or more) and answers the
  playlist text; fMP4 headers are rewritten to `hls/<stem>/<stem>-1.mp4`.
  Its segments come through the legacy route
  `/Videos/{id}/hls/{playlistId}/{segmentId}.{ext}`, which counts the
  request on the job whose playlist name contains `playlistId` (Jellyfin
  may pick a segment file there and count nothing; we pick the
  playlist).
- The legacy routes resolve names inside the transcode folder only
  (`..` or `%2F` give 400 "Invalid segment."); the legacy
  `stream.m3u8` route is always 400, as in Jellyfin.
- End-to-end tests must make seeks unambiguous: at 640x360 ffmpeg is far
  faster than real time, so a jump of a few segments may be waited for
  instead of restarting (Jellyfin's rule, not a bug). The seek test uses
  a 10-minute source and jumps to segment 290.
- Segment-parallel groups (ADR 0024, foxden-media `segment_workers`): a
  chunk must start and end exactly on the segment grid. With
  `-noaccurate_seek` a chunk starts at the keyframe before its boundary
  (0.4 s early on a 12-frame MPEG-2 GOP), its whole `force_key_frames`
  grid shifts, and chunks meet with gaps or short segments. So chunk
  commands (`CommandLine::hls_chunk`) seek exactly and end with `-to`
  in the source's time (`-t` with `-copyts` stops far too early). Video
  then joins frame for frame; AAC overlaps about 30 ms at each join, as
  at any restart. A copied stream is not trimmed by the exact seek: its
  packets start at the keyframe before the boundary, so a chunk copying
  audio (E-AC-3 to a Roku) repeated up to a GOP of the previous chunk's
  sound, the picture frozen meanwhile. Chunks pass `-copypriorss 0`,
  which drops copied packets before the start. The first chunk starts
  with decode times below zero (B-frames, AAC priming); the HLS muxer
  does not hand `-avoid_negative_ts disabled` to its MPEG-TS segments,
  which then moved the whole first chunk 80 ms later, onto the second
  chunk's first two frames. MPEG-TS chunks pass
  `-hls_segment_options avoid_negative_ts=disabled`; fMP4 segments keep
  the times anyway. Chunks other than the first write their own playlist
  (`<stem>.chunk<n>.m3u8`) and fMP4 header (`<stem>-1-chunk<n>.mp4`), but
  their segments keep the playlist's stem. A worker stopped with `q`
  finalizes a short last segment: the coordinator deletes the last file
  of every chunk that did not finish.
- `hls_transcode` with a group: a segment is complete once the next one
  in its chunk exists or its chunk is done, never because a later file
  exists (another worker may be ahead); the fMP4 header (-1, in no
  chunk) once it and segment 0 exist. Without that last case a header
  request waited for the whole group to finish. The current index is
  the group's frontier; a request is waited for when a worker has taken
  its segment, however far ahead; a restart does not delete the newest
  file (the group deletes its own unfinished segments as it stops).
- Preset changes during playback (ADR 0025, `preset_step`,
  `change_preset`) are judged on segment requests, also for segments
  already written (the usual case when the encoder runs ahead). The old
  job can write past the chosen segment between the decision and the
  kill, so every segment from it on is deleted after the kill: a stale
  next segment makes `wait_until_complete` serve a half-written one. The
  restart is a seek restart at the segment being written; its start
  time is the requested segment's plus whole segment lengths (only
  equal-length plans transcode). x264 presets write different picture
  parameter sets unless `ref` is pinned (`STEPPED_REFERENCE_FRAMES`):
  without it the rewritten fMP4 header differs from the one the client
  holds. Where two encodes meet, B-frames repeat one decode time, and
  the new encode may begin a frame or two before the boundary (the seek
  runs without `-accurate_seek`): an overlap players replace, as at any
  of Jellyfin's restarts, never a gap.
- A transcode needed only for the audio (video `copy`) goes to ffmpeg:
  `RemuxSource::check` declines jobs that do not copy every stream. Such
  a copy runs far ahead of any client (a 640x360 source copies in well
  under a second), so tests cannot count on a restart for a far
  segment: it is usually written already. `-readrate 10` slows HLS
  copies only with segment deletion on.
- End-to-end tests that wait must ping the playback (the fixture's HLS
  ping timeout is 1.5 s) and must not block the test runtime (a
  synchronous ffprobe stalls the stderr reader and so ffmpeg's progress).
- Progressive transcodes (`progressive_transcode`, P12.3a5a): the native
  remux declines progressive jobs (it writes HLS segments only), so the
  chain picks ffmpeg. The output is `<md5>.<container>` in the transcode
  folder; an existing file (another request of the same playback) is
  sent as it is, attached to its job if one still runs. Responses carry
  `Accept-Ranges: none` and no length; HEAD answers the type without
  starting ffmpeg.
- `ProgressiveReader` waits 50 ms at a time for more bytes while the job
  runs; once ffmpeg has exited it reads one more time before ending (the
  last bytes may land between a read and the exit check). Without a job
  it gives up after 30 s. Dropping it ends the request, so a client that
  hangs up starts the progressive timer (10 s).
- `encoding_query::read` with `HlsAction::Progressive` reads a
  progressive stream's query; the route's `.{container}` wins over the
  `container` parameter.
- Universal audio transcodes (`universal_transcode`, P12.3a5b) build
  their `EncodingRequest`s field by field as `UniversalAudioController`
  fills its DTOs (no query round trip). The HLS branch answers the audio
  master playlist; its variant URL repeats the universal query (plus
  `SegmentContainer` and `TranscodeReasons`) and resolves to
  `/Audio/{id}/main.m3u8`, so the audio HLS routes and ffmpeg take over.
- `TranscodeReasons` are read from the decision's transcoding URL (the
  DTO does not carry them) and kept comma-only: Jellyfin appends the
  flags enum's `A, B` unencoded to the variant URL, and the space makes
  the URL invalid for strict clients.

## Web client islands (foxden-web, Leptos 0.8, P15.3)

- Server rendering needs an islands `SsrSharedContext` on the owner, and
  the page's views must be built inside that owner (`page_shell::render`
  takes a closure): components run when the view is built, and an
  island with `children` unwraps the current shared context at once (a
  panic otherwise).
- Island children arrive wrapped in `<leptos-children>` inside
  `<leptos-island>`; both are inline custom elements, so a grid around
  them sees one child. The style sheet gives both `display: contents`.
- Reactive text inside `<style>` renders but does not hydrate (no marker
  is possible there): the island never updates it. Bind a reactive
  `style` attribute instead.
- Island export names (`VideoPlayer_<hash>`) are hashed in the macro;
  server and WASM builds agree as long as both come from the same
  source, so rebuild the package (`cargo xtask web-build`) with the
  server. The server hashes the package's files once at start
  (`WasmPackage`) and serves them below `web/pkg/<version>/` as
  `immutable`: restart it after a web-build, or browsers keep the old
  files under the old address.
- `leptos` without features compiles (the workspace's host builds turn on
  `ssr` through foxden-server); island props need `serde` as a normal
  dependency, since the macro derives through it.
- Pages link relative to `<base href="{BaseUrl}/">` (`web/item/x`,
  `Items/x/Images/...`), and an island's `fetch("Sessions/Playing")`
  resolves against it too. `Location` headers do not: redirects use
  `BasePath::web()`. A bare `#anchor` link would also resolve against
  the base, so in-page anchors need the page's own path.
- `view!` cannot spell attributes that are Rust keywords (`as` on
  `<link>`); the prefetch link goes without it. SVG `<use>` is written
  `<use href=...>` (the macro maps it to `r#use`).
- A popover element is hidden by the browser's own `:not(:popover-open)`
  rule; showing the drawer as a sidebar on wide screens overrides
  exactly that selector, and `position`, `inset` and `margin`, which the
  popover's default styles set.
- Moving a playing `<video>` with `insertBefore` within one task keeps
  it playing in Chrome (the pause on removal is checked later); the
  swapper uses `moveBefore` where it exists, which keeps all state.
- Pages must not pass their request's extensions to the API router as
  they are after routing: they hold the page route's path parameters,
  and the API router extends them with its own (as for nested routers),
  so an API route's `Path` extractor sees one parameter too many and
  answers 500. foxden-server keeps a copy from before routing
  (`foxden_web::keep_api_extensions`, `ApiExtensions`), which `Caller`
  passes on.
- HLS transcodes restarted for a seek (`-ss ... -noaccurate_seek
  -copyts`) start their first segment at the keyframe before the seek,
  seconds before the playlist's time for it. A player that picks the
  next segment from the buffered end loops on that segment; ours goes on
  in order after a seek (`hls_loader::feed`).
- A service worker's scope cannot reach above its script's folder unless
  the script's response says `Service-Worker-Allowed`; `web/sw.js` allows
  the base URL so poster images (`/Items/...`) are cached.
- When the first page has no islands, `navigation.js` loads the package
  itself for the next one, from the addresses every page's `<body>`
  names (`data-package-js`, `data-package-wasm`), never running script
  text from a fetched page, and hydrates the new islands as Leptos's
  loader would (document order, a nested island after its parent's
  `$$on_hydrate`). Islands are marked `$$hydrated` and skipped after,
  or a docked player returning to its page is hydrated a second time
  over its live DOM (a hydration panic, `unreachable` in release WASM).
- Islands keep their state for the tab's life (the swaps never unmount
  them): an island holding page content as `children` keeps every copy
  it was given. The library grid's card size slider is plain HTML that
  `navigation.js` drives for that reason (`poster_grid`).
- An island's typed view sits inside the server page's: the player
  island (P15.9c) pushed `item_page`'s view type past rustc's default
  query depth in the release build only (debug and clippy built), hence
  `#![recursion_limit = "256"]` in foxden-web. `.into_any()` inside the
  island also fixes it but costs about 70 KB of WASM; on the page side
  it does not help.
- Jellyfin marks an item shorter than `MinResumeDurationSeconds` (300 s)
  played on stop instead of keeping a position, so the short demo films
  never offer "Resume": set `PlaybackPositionTicks` through
  `POST /UserItems/{id}/UserData` to test it.
- Headless Chrome has no `audioTracks` (it is behind "Experimental Web
  Platform features"), so it only plays a file's first audio track:
  the device profile must keep `IsSecondaryAudio Equals false`, or the
  server direct-plays and the chosen track is never heard.
- The server encodes a video transcode in the first codec of the
  transcoding profile's `VideoCodec` that the encoding options allow
  (`AllowHevcEncoding`, `AllowAv1Encoding`). jellyfin-web lists HLS in
  fMP4 as AV1 (not on mobile browsers other than Safari), HEVC, H.264,
  VP9, and moves the user's `preferredTranscodeVideoCodec` first. The
  web client listed H.264 first until 2026-12-19, so allowing HEVC or AV1
  encoding changed nothing for it. The direct play lists keep H.264
  first.
- A web channel event handler (wasm-bindgen `Closure`) must not
  disconnect and drop itself while it runs: mpv's `finished` and `error`
  handlers defer stopping to `spawn_local`.
- Under a dark `color-scheme` Chrome paints the canvas dark even when
  `html` and `body` are transparent; a page that must show what lies
  beneath it (a desktop app's mpv) drops the scheme while it does.
- `Children` (and `.into_any()`) erase view types at a real WASM cost:
  passing two existing components into the Now Playing view as children
  cost 27 KB. Prefer placing components directly, or plain DOM for
  repeated rows.
- `backdrop-filter` (like `transform` and `filter`) makes an element the
  containing block of its `position: fixed` descendants: the music
  bar's overlay would be confined to the bar while it has one.
- Lazy islands (`#[island(lazy)]`, P15.10f) only work after
  `wasm-split-cli` (the module must be linked with `--emit-relocs`, and
  wasm-bindgen run on the split main module with `--keep-lld-exports
  --no-demangle`); an unsplit module imports from
  `__wasm_split_placeholder__` and does not start. Their hydrate
  functions are async (the chunk loads first); Leptos's island script and
  `navigation.js` call them the same way. Chunk file names carry a hash
  of the island's source position, so they change between builds: clear
  `site/pkg/` before splitting (`web-build` does). wasm-opt prints
  "unknown name subsection with id 3" on split modules; harmless.
- A lazy function of our own (`ass_overlay::load_renderer`) uses
  `wasm_split` through `leptos::wasm_split` with `fallible`: Leptos's
  `#[lazy]` panics when the chunk cannot load, which aborts the whole
  module. Split functions cannot be `async`; return a boxed future. Keep
  everything the chunk runs reachable only from that function (here
  behind `Box<dyn AssDisplay>`), or the splitter leaves it in a shared
  chunk.
- ASS font sizes are line heights (ascent plus descent, as VSFilter's
  `lfHeight`), not CSS em sizes. libass takes the OS/2 Windows ascent
  and descent; Canvas `fontBoundingBox*` gives hhea's, which is smaller
  for many fonts (Roboto by 12%): take a carried font's extent from its
  file (`ass_fonts::extent_for`), and measure the bounding box only for
  fonts the video does not carry. Canvas `letterSpacing` is not in web-sys 0.3.107 (set it
  with `Reflect`). Semi-transparent outlines and shadows drawn with
  `strokeText` over `fillText` darken where they overlap: draw them
  opaque on a scratch canvas and copy with `globalAlpha`.
- `PlaybackInfo` names a default subtitle only for a track flagged
  default (or forced): a test file needs `-disposition:s:0 default`.
- Canvas 2D draws only affine maps: libass's `\frx`/`\fry` perspective
  becomes an orthographic flattening (`ass_transform`). Clip regions set
  with `clip()` survive nested `save`/`restore` pairs and also clip
  `drawImage` copies from the scratch canvas; set the event's clip
  before drawing its passes and restore it after.
- The Jellyfin Android app (org.jellyfin.mobile) is not an API client:
  it is a WebView around the server's own web client, written for
  jellyfin-web. It loads the server's root and gives up after 10 s
  ("Connection cannot be established") unless a script whose path
  matches `.*/main\.[^/\s]+\.bundle\.js` loads; it answers that request
  with its own script (its native shell, then the file again with
  `?deferred=true`). When the page requests
  `.../sessions/capabilities/full` it reads localStorage's
  `jellyfin_credentials` (`Servers[0].UserId`, `.AccessToken`) and fails
  the same way without them. So every page links
  `asset::APP_BRIDGE` (`main.<hash>.bundle.js`, a classic script that
  runs nothing, never cached, skipped by the service worker so the app
  sees each request), and navigation.js keeps `jellyfin_credentials`
  while signed in, its `ManualAddress` the base URL with its base path
  and no trailing slash, as jellyfin-web writes it. Only inside the app
  (`window.NativeInterface`): in a browser that key may belong to a
  jellyfin-web on the same origin under another base path, and writing
  or removing it signs that one out. The app's shell has no mpv bridge (`window.api`), so
  playback stays in the page. Its back button calls
  `window.NavigationHelper.goBack()` and its server list is
  `NativeShell.selectServer()`: jellyfin-web makes `NavigationHelper`
  from a plugin the app hands it (`NativeShell.getPlugins()`), which
  this client does not load, so navigation.js defines its own (closes
  what is open, then `history.back()`, or `NativeInterface.exitApp()`
  on the home and sign-in pages, as jellyfin-web's router) and shows
  "Select Server" only when the shell has `selectServer`. Without them
  back does nothing and the app's server list is out of reach.
  Music behind other apps needs the app's media notification: its
  WebView has no Media Session API, and only
  `NativeShell.updateMediaSession` (the track, position and paused
  state, as jellyfin-web's `mediaSessionSubscriber` sends it) starts the
  app's foreground service; without it Android stops the page about 30 s
  after the app leaves the screen, whatever its battery settings.
  `hideMediaSession` ends it. The notification's buttons and headset keys
  run `window.NavigationHelper.playbackManager.<action>()` (`unpause`,
  `pause`, `playPause`, `previousTrack`, `nextTrack`, `rewind`,
  `fastForward`, `stop`, `seekMs(ms)`), so navigation.js defines that too
  (`media_session.rs`). A `pause` comes when headphones are unplugged:
  it must not toggle. The video player reports there too (P37.2), so a
  video also plays on behind other apps.
  `cargo xtask web-check android-shell` plays the app's part. Clients on the API (Android TV, Findroid,
  Swiftfin, Kodi) need none of this.
- The video player's "Audio only" (P37.2) asks `PlaybackInfo` again (a
  new play session, the same source and audio stream) and plays
  `Audio/{id}/master.m3u8` of that source (`PlaybackPlan::sound_alone`:
  AAC stereo, fMP4 for our loader, MPEG-TS for native HLS) in the same
  `<video>`, which shows the poster without a picture. HLS segments
  refuse `startTimeTicks` (400, as Jellyfin's "StartTimeTicks is not
  allowed"), so the position is sought after loading
  (`Player::loaded`), as for video. Not with a desktop app's mpv.
  When the page leaves the screen (`visibilitychange` on the document)
  while a video plays, the player switches to the sound alone by itself
  (P37.3; not paused, in a SyncPlay group or picture-in-picture), since
  phones stop a video element in the background sooner than its sound;
  back on the screen a card offers the video. An episode that plays next
  by itself keeps the sound alone (`audio_only_switch::carry`, held in
  the wasm module, which stays loaded across navigation.js's page
  swaps); nothing is kept per show or device (the user's choice).
- Chrome's demuxer (desktop and the Android app's WebView) will not open
  a FLAC file whose PICTURE block has an empty MIME type ("FFmpegDemuxer:
  open context failed", media error 4); ffmpeg only warns ("Could not
  read mimetype from an attached picture"). Some taggers write them (a
  24-bit web release in the test library). Direct play serves such a
  file with that block's type byte changed to PADDING
  (`foxden_api::flac_picture_fix`): one byte, so lengths and ranges stay
  as on disk, and the file is never written.
- The video and music players are lazy islands: a click on "Play"
  before the island has loaded does nothing. The browser checks click
  again until the player answers (`playVideo`, `playAlbum` in
  `crates/foxden-web/checks/setup.mjs`).
- A card is a link, and a link cannot hold buttons or forms: a card with
  a menu is wrapped (`.card-frame`) with the "⋯" button and its popover
  beside the link. `cargo xtask web-check navigation`
  (`crates/foxden-web/checks/navigation.mjs`) checks that a playing
  video docks and comes back, and that music plays on across pages.
- `preventDefault` on an Escape keydown cancels the browser's close
  request for an open popover: a page-wide key handler must leave keys
  alone while `:popover-open` matches, or Escape stops closing popovers.
- The server answers the typed display preferences it keeps in columns
  (`enableNextVideoInfoOverlay`, ...) in `CustomPrefs` as C# prints
  booleans, "False"/"True", and "False" also when never set. jellyfin-web's
  `toBoolean` knows only "true"/"false", so it falls back to its default;
  ours reads them the same way and keeps its own copy where the
  distinction matters (ADR 0037 notes).
- Grid cards have `content-visibility: auto`, which contains their paint:
  an outline or shadow drawn outside a card's box is clipped. Draw
  selection rings inside (`outline-offset` below zero).
- `theme.css` is one global stylesheet: a new class name can collide with
  a component's (the dashboard's session line first used `.now-playing`,
  the music player's full-screen layer, and covered the page). Search
  the stylesheet before naming a class.
- A component is called when its `view!` is evaluated, not when the page
  renders: one that reads context (`expect_context::<Translations>()`,
  `SpoilerProtection::current()`) must be built inside the body closure
  given to `page_shell::render`, where the context is provided. Load the
  data before, build the views inside (`user_edit_page::TabContent`).
- `navigation.js` sends forms itself: it reads a submit button's
  `formmethod`/`formaction` before the form's. A GET form that also
  posts (the folder browser pages) relies on that; keep it when changing
  the submit handler.
- Phones: a page that scrolls sideways is nearly always a grid track
  of `1fr` (its minimum is the content's width: use `minmax(0, 1fr)`),
  a `select` whose longest option sets its width (give it
  `max-width: 100%`), an unbroken path (`overflow-wrap: anywhere`), or
  a table (wrap it in `.table-scroll`). An island's `children` cannot
  be optional: pass `""` where there are none.
- `DELETE /Items/{id}` refuses an item the user may not delete with a
  401 ("Unauthorized access", as Jellyfin), which `ApiClient` reports as
  `ApiFailure::Unauthorized` and `PageError` turns into the sign-in
  page. A page calling it (`item_delete_page`) catches that and says
  the delete failed.
- A page linked to a file download (`download` attribute) must not
  be fetched by the page script: `navigation.js` leaves such links to
  the browser; a GET form there would fetch the whole file.

- Picture-in-picture (`requestPictureInPicture`) and the document's
  PiP fields are among web-sys's unstable APIs: the player calls them
  through `Reflect`. The browser refuses the request without a user
  gesture and before the video's metadata has loaded; in a scripted
  headless check, start playback and click with
  `Input.dispatchMouseEvent`, not `element.click()` from `evaluate`.
- The trickplay bubble's thumbnail is a CSS background positioned in
  pixels: don't let CSS scale `.seek-thumb` (e.g. `max-width`), or the
  offsets point at the wrong tile.
- Remote control (P23.7a): the server sends a session's commands to the
  socket that last received data, and a browser in a SyncPlay group has
  two (the page's and the SyncPlay bar's), so the bar passes `Play`,
  `Playstate` and `GeneralCommand` on to `navigation.js`
  (`foxden-socket-message`). Capabilities live in the server's memory
  only: they are reported again whenever the socket opens.
- A paused video stays "active" for docking (`activePlayer`), so it is
  not the test for who follows a remote command: a video playing or in
  the theatre view, else a showing music bar, else a paused video.
- Most pages load no WebAssembly: a remote `Play` of tracks on such a
  page sets the music cookie and loads the page again, which brings the
  music player; the request waits in session storage
  (`remote_command::PENDING_PLAY`). Browsers play without a gesture
  only in a tab the viewer has used.
- Leptos writes the text of `<style>` and `<script>` unescaped: text
  that is not ours (the branding's custom CSS) must not hold `</`
  (`PageBranding` writes `<\/`, the same to CSS).
- navigation.js keeps the `<head>` when it swaps pages, so anything a
  page's head carries that can change (the branding's CSS) is copied in
  by the swap; changing the text of the nonced style element is allowed
  by the page's CSP, adding a new one with the fetched page's nonce is
  not. Per-browser CSS goes into an adopted stylesheet, which CSP does
  not govern.
- Web Audio (P23.8j2, `MusicGain`): an `<audio>` element passed to
  `createMediaElementSource` is heard only through its context, and a
  context made before the page was interacted with stays suspended (no
  sound at all). Route an element only once `resume()` has left the
  context running; until then play it unrouted. Chrome and Firefox
  still apply the element's `volume` before the graph (Safari does
  not, as jellyfin-web notes), so the deck's volume and crossfade work
  unchanged.
- `EnableLUFSScan` is off in a library made through the API without
  options (Jellyfin's `LibraryOptions` default); jellyfin-web's add
  library dialog ticks it. A preview library made with curl needs it
  set (`POST /Library/VirtualFolders/LibraryOptions`) before the
  normalization task measures anything.
- Web Audio routing (`MusicGain`, `EqualizerChain`, P23.8p): a media
  element can be given to `createMediaElementSource` only once, and
  from then on it is heard only through the graph, so route it once
  and keep the route (switching the equalizer off rebuilds the chain
  behind it, not the source). A context stays suspended until the page
  has been interacted with: route only once `resume()` leaves it
  running. An element playing from another origin without CORS is
  silent through the graph: `plays_from_here` checks the source first.
  `BiquadFilterNode`'s shelves ignore Q, so AutoEQ's shelves are
  `IIRFilterNode`s with the cookbook's coefficients.

## Native audio codecs (Phase 17)

- The harness's reference is jellyfin-ffmpeg's decode of the same
  Matroska or MP4 stream. From Matroska it trims nothing at the start, so
  decoders run with symphonia's gapless trimming off; MP3 decoded by
  symphonia then runs 240 to 820 frames longer than ffmpeg's (ffmpeg
  drops the last frame's padding), within the one-frame tolerance.
- symphonia 0.6 takes packets through `decode_ref(&PacketRef)`; its own
  format readers are not used. Channels go in as `Position::from_count`.
- symphonia hands FLAC and ALAC setup in other shapes than our demuxers
  store them: FLAC wants the bare 34-byte STREAMINFO (Matroska has the
  `fLaC` marker and blocks, MP4 the whole sample entry with `dfLa`
  inside), ALAC the 24- or 48-byte cookie (MP4: the inner `alac` box);
  `symphonia_decoder::symphonia_extradata` cuts them out.
- symphonia decodes Vorbis in Vorbis channel order; the wrapper reorders
  3 to 8 channels as ffmpeg does (`ff_vorbis_channel_layout_offsets`).
  Even so its 5.1 decode of libvorbis 320k is wrong (about 10 dB on front
  left against jellyfin-ffmpeg, worse elsewhere) while stereo reaches
  138 dB, so Vorbis stays on ffmpeg (not enabled). symphonia's first
  Vorbis packet gives 128 frames ffmpeg drops (lag 128).
- ALAC is checked in stereo only (16- and 24-bit); ALAC's own 5.1 order
  (C L R Ls Rs LFE) is untested.
- symphonia's AAC decodes AAC-LC in mono and stereo only (more channels
  fail with "aac too complex" at the first packet; no SBR/PS), so
  `SymphoniaDecoder` declines other AudioSpecificConfigs up front and
  those streams stay on ffmpeg. MP4's `esds` holds the config inside the
  sample entry; foxden-media's `remux_track::entry_config` cuts it out.
- From MP4, jellyfin-ffmpeg applies the edit list and drops AAC's 1024
  priming frames; our decode keeps them (lag 1024 in the harness). The
  native transcode path (P17.7) must trim by the edit list.
- Opus: `opus-decoder` 0.1.1 panics on an overflowing shift
  (`celt/vq.rs`) in debug builds; `opus-pure` 0.2.6 (a libopus 1.6.1
  port, decoder and encoder) is used instead. Its multistream decoder
  knows only the standard layouts of mapping families 0 and 1, so other
  tables are declined; family 1 comes out in Vorbis order and is
  reordered like Vorbis. The 312 frames of pre-skip are not trimmed
  (lag 312 in the harness).
- AC-3/E-AC-3 (`oxideav-ac3` through `OxideavDecoder`): asked for `F32`
  with no channel count it decodes without downmix, interleaved, in WAVE
  order, with full DRC (ffmpeg's defaults). Its frames carry no channel
  count; the wrapper derives it from the bytes per frame. Dither makes it
  differ from ffmpeg by flat noise (ADR 0040 notes): 33 to 38 dB on the
  noisy clips, 67 to 83 dB on the probe fixtures' tones.
- DTS (`oxideav-dts` through `OxideavDecoder`): planar `i32` samples on
  a 32-bit scale (divide by 2^31, not 2^23), channels in the core's order
  (C, L, R, SL, SR, then LFE as one more plane); the wrapper reads AMODE
  from the packet's frame header and sorts the channels by ffmpeg's mask
  order (`channel_order::dts_offsets`). DTS-HD extensions are ignored, so
  a DTS-HD MA stream decodes as its lossy core; there is no DTS-HD clip
  to check that (jellyfin-ffmpeg cannot encode one).
- Opus encoding (`NativeOpusEncoder`, `opus-pure`): set as ffmpeg's
  libopus encoder is by default (complexity 10, unconstrained VBR;
  opus-pure's own defaults, 9 and constrained VBR, came out 1 dB worse).
  Stereo reaches 24.7 dB against libopus's 24.6 dB at 138 kbit/s for a
  128 kbit/s target. opus-pure's surround encoder splits the bit rate
  evenly with no LFE mode (libopus allocates for surround), giving 4 dB
  less at 25 % more bits on 5.1, so more than two channels are declined.
  The OpusHead is serialised by us (opus-pure's is crate-private);
  `write_ogg_opus` rebuilds the header for its Ogg writer.
- AAC encoding (`NativeAacEncoder`) uses oxideav-aac's unreleased
  master, pinned by commit: 0.1.7 computes its MDCT by the O(N^2) formula
  and counts bits by writing them, which encodes slower than real time
  (52 s for 30 s of stereo); master runs at about 30x on the test signal
  and 6x on real music (release build), where jellyfin-ffmpeg's `aac`
  runs at about 90x (2.0 s of CPU for a 3-minute track, 2.1 s with
  `-cpuflags 0`: its speed is C, not assembly). The gap is algorithmic:
  oxideav-aac's rate search re-quantises and re-prices the whole frame
  per pass (more passes on dense music), computes `|x|^0.75` with
  `powf` per coefficient per pass in f64, and allocates per pass, where
  ffmpeg computes `|x|^0.75` once per frame, scales it per scalefactor
  and prices band by band with early exits. Candidate upstream
  contributions (with deadzone rounding and a bit reservoir, below). Neither has a bit reservoir, so
  it spends a little under the target (125 kbit/s for 128), and both
  round quantised values at 0.5 where ffmpeg's `aac` uses 0.4054 (about
  0.6 dB on master). Its default low-pass (0.26 Hz per bit/s per
  channel, 12.5 kHz at 96 kbit/s stereo) is lower than ffmpeg's, so the
  wrapper sets ffmpeg's `AAC_CUTOFF_FROM_BITRATE`. It runs one hop behind:
  1024 frames of priming (pts -1024) and a flush unit at the end; a file
  without that pts (ADTS, or a remux of one) plays 23 ms late.
- The encoder harness's SNR means little on noise: lossy encoders code
  noise bands as noise, so a burst-of-noise signal reads 3-5 dB for
  ffmpeg's own encoders. Its transient signal uses struck tonal notes.
- The test signal's LFE (channel 3 of six or more) carries only 50 and
  80 Hz: lossy encoders low-pass the LFE, which made every 5.1 round trip
  read 0 dB.
- `docs/codec-status.md` records SNRs to 0.1 dB, and lossy encoders'
  float paths differ slightly between CPUs (Opus stereo read 24.7 dB in
  the cloud, 24.8 dB on the laptop). Regenerate it on the machine that
  runs the checks when only such digits move.

## Burn-in scripts (foxden-media `BurnInScript`, P17.6c)
- ffmpeg's SubRip path has quirks the burn-in script keeps, all checked
  against `-c:s ass` (testdata/subtitles/burn-in): empty lines inside a
  cue are skipped by the demuxer, but a line of spaces ends the
  decoder's text; a line starting with a number is held as the next
  index and dropped before a timing line (kept after the last cue);
  milliseconds are read as written (`,5` is 5 ms); only the first
  `{\anN}` block survives, any later `{\…}` block is dropped; `< b >`
  is bold; `X1:… Y2:…` boxes become `{\an5}{\pos}` scaled from 720x480.
- A WebVTT block whose times do not read ends the whole file in ffmpeg,
  and empty cues give no event.
- ffmpeg's `ass` encoder writes the end as the rounded start plus the
  rounded duration; libass itself gets milliseconds.
- A script line cannot carry those milliseconds: libass reads a line's
  times in centiseconds (below), so `BurnInScript` keeps SubRip and
  WebVTT cues beside the header with their own times (`cues()`), and
  `burnt_subtitles` adds them to the parsed script as events.
- A negative duration (left on the last cue when its end comes before
  its start: the demuxer's queue fixes the others) becomes libavcodec's
  `end_display_time`, an unsigned 32-bit count of milliseconds, about
  49.7 days: the `subtitles=` filter shows that cue to the end. A 0
  duration shows nothing.

## ASS burn-in rendering (foxden-ass `raster`, ADR 0058)
- foxden-ass reads scripts as libass does (`ass.c`), not as the format
  is usually described: an event time is `sscanf("%d:%d:%d.%d")` with
  the last number in centiseconds whatever its digits (`0:00:01.5` is
  1.05 s, `0:00:01.500` 6 s, `0:00:05` without a fraction 0); an event
  whose Start does not read starts at 0 and is kept; `Format` field
  names match in any case (`FontName`, `Fontname`), while the keys
  (`Format:`, `Style:`, `Dialogue:`, `[Script Info]` names) keep theirs.
- `LayoutResX`/`LayoutResY` (libass 0.17, both needed) come before the
  video's size as the resolution unscaled borders and shadows
  (`ScaledBorderAndShadow: no`) follow. libass also derives its pixel
  aspect correction from them (glyphs stretched by the frame's aspect
  over theirs), which foxden-ass does not do: it matters only when the
  two aspects differ (anamorphic sources).
- `ScaledBorderAndShadow` is no unless the script says yes (libass's
  `parse_bool`: `yes` as a prefix in any case, or a number above 0).
  Unless the script names it, a `Format:` line other than the standard
  one (names in any case, `Actor` for `Name`) makes it yes, and so does
  ffmpeg's converted SubRip of 2014-2020: the `; Script generated by
  FFmpeg/Lavc` comment, exactly the `ScriptType` and `PlayRes` headers
  among the ones libass notes, and one style named `Default...`. Those
  scripts were written when libass defaulted to yes. The standard
  format compared with is ASS's for an ASS track (`[V4+ Styles]`, or
  `ScriptType: v4.00+`), else SSA's.
- `\blur` and `\be` scale by the picture over the layout resolution
  (`LayoutRes`, else the video's size) whatever `ScaledBorderAndShadow`
  says (`Scale::blur`, libass's `blur_scale`): a 384x288 script on a
  1080p frame blurs 1 frame pixel per unit, not 3.75.
- A section without a `Format:` line is read by the standard one (SSA's
  for an SSA track, else ASS's), as libass does for scripts older than
  format lines.
- cosmic-text panics ("no default font found") when it shapes with no
  fonts at all: `RasterFonts` draws nothing then, and `has_fonts`
  tells the caller to leave the job to ffmpeg.
- fontdb's fontconfig support sets the generic families from the last
  `<alias>` rule's first family, installed or not, and cosmic-text's
  `FontSystem::new` overrides them with "Open Sans". `FontAliases`
  replays fontconfig's alias rules instead: in configuration order, over
  a family list that grows as rules match (a rule sees only families
  already in the list, so following aliases recursively picks the
  wrong font), first installed family wins. This is what maps `Arial`
  to Liberation Sans and a missing family to the system's sans serif,
  as libass gets them from fontconfig.
- Font sizes are libass's: the ASS size is the OS/2 Windows ascent plus
  descent (hhea when absent), not the em.
- A player asks for all of a video's fonts at once, and each request
  for a missing font starts the folder's extraction: unserialized, they
  clashed on the same `.partial` files and the losers answered 404 (seen
  on real releases with a dozen fonts on slow storage). Extractions of a
  folder take turns (`AppState::attachment_extractions`, `KeyGates`),
  and a request that waited looks for its file again first.
- On the GPU path (P16.10e) `AssRasterizer::render` answers `Unchanged`
  while the same events show; each segment's encode starts a new
  pipeline with nothing uploaded, so it calls `forget()` first, or a
  cue showing across a segment cut vanishes from the second segment.
- HLS playbacks made natively are keyed by their burnt-in subtitle
  (`HlsJobKey::burnt_subtitle`): without it, switching subtitles in the
  same play session kept serving the transcode opened for the first.
- foxden-media's GPU test clip runs at 10 fps: cue times there must sit on
  multiples of 100 ms to test inclusive starts and exclusive ends.

## GPU pipeline (foxden-gpu, Phase 16, ADR 0041)
- Mesa's ANV (Intel) hides Vulkan Video unless `ANV_DEBUG` names
  `video-decode` and `video-encode` (Mesa 26.3.1,
  `anv_physical_device.c`): without them the device lists no
  `VK_KHR_video_*` extension and no video queue family. `INTEL_DEBUG`
  has no video word. Mesa reads `ANV_DEBUG` once, when the driver loads,
  splitting words at commas, spaces and new lines (`all` sets every
  word). The decode switch alone leaves the device decode-only, and
  foxden then declines every transcode to ffmpeg. ANV encodes only up to
  Xe-HPG (`verx10 <= 125`, the Arc A-series), so Xe2 and newer stay
  decode-only even with the switch. H.265 decode also needs the HuC
  firmware loaded. Mesa's `video-codecs` build option defaults to the
  patent-free codecs (AV1, VP9): a Mesa built that way has no H.264 or
  H.265 at all. `driver_switches` names the switch in the start-up log;
  `IntelVulkanVideo` in `transcoding.toml` sets it (ADR 0074).
  RADV and NVIDIA offer video without a switch, so the GPU tests on
  RADV never see this.
- ANV offers CBR and VBR rate control only with the HuC firmware on
  Gen12 and newer, and in Mesa 26.3.1 only for H.264 and H.265: its AV1
  encode profile lists just `DISABLED` (a fixed quantiser; later Mesa
  adds AV1). The GPU pipeline encodes with VBR, so the capability probe
  leaves out encode profiles without it and their jobs go to ffmpeg
  (`capability_query::offered`); the encoder's own check would only fail
  the segment ("not supported by the GPU: rate control VBR").
- A pointer put into a Vulkan create info must point into something that
  outlives the call. `for extension in CONST_ARRAY` copies each element
  into the loop variable, so `extension.name.as_ptr()` dangles (every
  name read as the last one); RADV accepted it and only the validation
  layer noticed. Keep such tables `static` and iterate by reference.
- vulkanalia builders come from the `vk::HasBuilder` trait; its
  `get_physical_device_queue_family_properties2` wrapper leaves `pNext`
  unset, so queue-family video properties need the raw command
  (`instance.commands()`), with the chained structures prepared first.
- Unsupported profiles answer `vkGetPhysicalDeviceVideoCapabilitiesKHR`
  with `VK_ERROR_VIDEO_PROFILE_*_NOT_SUPPORTED_KHR` (or
  `FORMAT_NOT_SUPPORTED`): treated as "not supported", not as a failure.
  Profiles are only asked for when a queue family lists the codec
  operation.
- RADV (Mesa 26.3) on an RDNA3 APU: H.264 to 4096x4096, level 5.2;
  HEVC, AV1 and VP9 to 8192x4352, level 6.1; decode has no
  query-result-status support, encode does.
- libplacebo (`foxden-placebo-sys`): `pl_log_create` is a macro for the
  symbol `pl_log_create_<PL_API_VER>`, so linking against another
  version fails on purpose; bindgen binds the real name and `build.rs`
  re-exports it. Macros that expand to other macros or calls
  (`PL_VK_MIN_VERSION`, the `pl_*_params(...)` helpers) are not bound.
- `pl_vulkan_import` needs a device with graphics, compute and transfer
  queues and libplacebo's required features: in libplacebo 7.3xx only
  Vulkan 1.2 `timelineSemaphore` and `hostQueryReset`
  (`pl_vulkan_required_features`; walk its `pNext` chain to see).
  libplacebo submits to the queues it is given from inside its calls, so
  every other submit and `vkDeviceWaitIdle` on the device must take the
  same lock (`VideoDevice::lock_queues`, handed to libplacebo as
  `lock_queue`/`unlock_queue`).
- `pl_vulkan_wrap` of a planar image (NV12) makes per-plane views
  (R8, RG8): the image needs `MUTABLE_FORMAT | EXTENDED_USAGE`, and any
  view of the whole NV12 image then has to narrow its usage with
  `VkImageViewUsageCreateInfo` (a sampled NV12 view would need a YCbCr
  conversion). A wrapped texture starts held: release it before
  rendering, hold it back (with a timeline semaphore, required for
  planar images) before touching the image again.
- libplacebo reports some failures only in its log: a failed validation
  (a texture without the usage a call needs) logs an error with a
  backtrace and the call carries on, `pl_render_image` returning success.
  `pl_render_image` clears the target outside its crop, so a frame with
  padding (an encoder frame: 360 rows coded as 368) needs `TRANSFER_DST`
  for `pl_tex_clear`; without it every frame logged a backtrace, slow
  enough to stall HLS. The render and encode tests assert that
  `PlaceboStage::logged_errors()` did not move (a process-wide count, so
  a failing test can fail its neighbours too).
- libplacebo round trips chroma through full resolution, so even a
  same-size, same-colour render is not lossless in chroma (about 31 dB
  on testsrc2's colour edges); luma stays within dithering.
- cros-codecs (ADR 0043): `Nalu::next` takes the rest of the buffer as
  the last NAL unit, so `H264Stream::push` wants whole NAL units; its
  `Dpb` has no "needed for output" getter, but a bumped entry's
  `decoded_frame` is `None`, which is what `free_slot` reads. Its
  picture order count type 1 is wrong (whole cycle summed); ours follows
  8-9. A new picture starts at `first_mb_in_slice == 0` or at an SPS,
  PPS, SEI or access unit delimiter; slices of redundant coded pictures
  (`redundant_pic_cnt > 0`) are dropped, as ffmpeg drops them. HEVC is
  different: parameter sets and prefix SEI may come between the slice
  segments of one picture (7.4.2.4.4; decoding unit information SEI
  do), so `HevcStream` ends a picture only at the next one's first slice
  segment, an access unit delimiter or an end of sequence or bitstream.
- `GpuTranscode` and `GpuFrameSampler` push all their packets before
  following the stream's events, so `slot_count()` is by then the last
  sequence's. A segment that crosses an SPS change of DPB size holds
  pictures of another: decoders are made with each picture's own
  `slot_count` (sizing by the stream's lost the segment when the earlier
  DPB was larger).
- A new decode session starts with every DPB slot inactive; naming one
  no decode filled, as a reference or an output, is invalid Vulkan use.
  A damaged stream gets there without a format change the stream state
  sees: an H.264 profile_idc change alone keeps the DPB but needs a new
  decoder, and an AV1 sequence header of another size or depth keeps the
  reference frames. `DecodeSession` records the slots it filled
  (`DecodedSlots`) and refuses any other.
- vulkanalia's wrappers that return arrays of extensible structures
  (`get_physical_device_video_format_properties_khr`,
  `get_video_session_memory_requirements_khr`, the queue family
  properties) hand the driver uninitialised memory: no `sType`, a garbage
  `pNext`. The validation layer complains and the driver may crash
  (SIGSEGV in the decode test). Call the raw command with a vector of
  `Default` structures instead (`decode_limits::video_formats`,
  `video_session::memory_requirements`).
- RADV H.264 decode: DPB and output distinct (the DPB images allow only
  `VIDEO_DECODE_DPB` usage, so they cannot be read back), separate
  reference images, coded sizes 64x64 to 4096x4096, bitstream offsets
  aligned to 256 and sizes to 128. Its decode queue family has no
  transfer bit: read back on another queue.
- RADV H.264 encode (Mesa 26.3): coded sizes 128x128 to 4096x4096 (16x16
  granularity), no separate reference images (the DPB is one image
  array), two active references, CBR, VBR or disabled rate control,
  QP 1-51, quality levels all preferring no B pictures and a 60-picture
  GOP; the source format NV12 allows `MUTABLE_FORMAT | EXTENDED_USAGE`,
  so one image serves libplacebo's plane views and the encoder.
- ffprobe reports `r_frame_rate=48/1` for a raw 24 fps H.264 stream
  (x264's and ours alike): it counts VUI ticks as fields. Not a bug in
  the stream.
- The Vulkan Video std structures (`vk::video::StdVideo*`) have no
  `Default`; `StdZeroedExt::zeroed` makes them. Their flags are bindgen
  bitfields with `set_*` methods taking `u32`.
- In `vkCmdBeginVideoCodingKHR` the picture being decoded is listed with
  slot index -1 (not yet active); in `vkCmdDecodeVideoKHR` its setup
  slot carries the real index.
- A transcoded segment of an equal-length playlist starts between
  keyframes: `GpuTranscode` reads video from the keyframe before its
  start (`VideoCut::Decode`, nothing before the first keyframe read),
  decodes everything up to the first keyframe after its end, and
  encodes only the pictures shown inside it. The copied-video cut
  (`VideoCut::Keyframe`) would lose or repeat pictures here.
- The encoder's SPS/PPS go into the `avcC` record and every sample is
  stripped of them (`encoded_h264::length_prefixed`); each segment's
  encoder writes the same parameter sets as the one that made the init
  segment, since both come from the same settings.
- Run `scripts/gen-video-fixtures.sh "$JELLYFIN_FFMPEG_DIR"`: the
  framemd5 oracles must come from jellyfin-ffmpeg, and without the
  argument (the ffmpeg on `PATH`) a libx265 clip came out empty once.
- Open GOPs and segment cuts: the pictures a keyframe leads (HEVC RASL,
  H.264 leading B pictures) follow it in decode order but are shown
  before it. A transcoded segment ending at that keyframe must decode
  the keyframe and them; the segment starting there cannot (ADR 0047).
  When the end falls among them, the segment takes all of them, not
  only those shown inside: with hierarchical B pictures (x265's default
  pyramid) one shown inside can follow, and reference, one shown past
  the end (`segment_window::place_decoded`; stopping at the first shown
  past the end lost the pictures after it).
- libplacebo's tone mapping changes between versions (7.387 adds a film
  response and mastering clipping), and jellyfin-ffmpeg links its own
  libplacebo statically: the same filter arguments give visibly different
  HDR → SDR pictures. Compare the stage with an ffmpeg linked to the
  system libplacebo (`ldd`), and generate its references with that
  (ADR 0050). Jellyfin's `upscaler=none:downscaler=none` also changes
  chroma at sharp edges against the stage's default scalers.
- Vulkan HEVC encode on RADV (Mesa 26.3): 64x64 coding tree blocks
  only, input granularity 64x16, a minimum coded size of 130x128, one
  reference picture; round the coded size up to the granularity and crop
  with the conformance window (ADR 0055).
- Vulkan AV1 encode on RADV (Mesa 26.3) codes frames in whole 64x16
  blocks whatever the coded extent: a 192x136 picture came out as a
  192x144 frame (so 1080 rows would be 1088), and AV1 cannot crop it.
  Encode only aligned sizes (ADR 0056). AV1 encode also needs the
  `videoEncodeAV1` device feature enabled.
- SVT-AV1's `film-grain` on a clean source (testsrc2) gives grain too
  faint to test against (about 52 dB without it); `av1_heavy_grain`
  adds noise to the source first (`-vf noise`), which SVT-AV1 models.
- The libplacebo stage smooths chroma film grain (chroma goes up to full
  size and back down through filters): compare grain on luma.
- `Mp4Demuxer::seek`: a seek landing on the lead track's first sample
  (any time before its second keyframe) must rewind the other tracks to
  their first sample; placing them by decode time skips AAC's priming
  packet (time -1024) whenever the video starts at 0 (no B-frames, as
  SVT-AV1 and libvpx write).
- AV1 in MP4: a sample may leave out the sequence header OBU (it is in
  `av1C`); the GPU path leads key frame samples with `av1C`'s
  configuration OBUs.
- RADV (Mesa 26.3) decodes every inter frame of 10-bit VP9 (profile 2)
  wrong, ffmpeg's Vulkan decoder too; `vulkan::driver_quirks` declines
  it (ADR 0053). To re-check a new Mesa: decode
  `testdata/video/vp9_profile2.ivf` with an ffmpeg that has the Vulkan
  hwaccel (`-init_hw_device vulkan=vk -hwaccel vulkan -hwaccel_device vk
  -hwaccel_output_format vulkan`) and compare with jellyfin-ffmpeg's software decode (psnr
  filter, or the fixture's framemd5); drop the entry once they match.
- VP9 decode needs the `videoDecodeVP9` device feature enabled, not only
  `VK_KHR_video_decode_vp9`.
- cros-codecs' VP9 parser (0.0.6) panics on empty and short packets and
  unchecked superframe sizes, and misreads segmentation feature values
  (sign extension); foxden-gpu parses VP9 headers itself (ADR 0053).
- libvpx-vp9 through ffmpeg: alt-ref (hidden) frames need two passes
  (`-auto-alt-ref` is ignored in one pass); two tile columns need a
  width over 448; `-noautoscale` is an output option (before the output
  file) and keeps a stream's size changes in framemd5 output.
- Vulkan AV1 decode (RADV): `StdVideoAV1LoopRestoration::LoopRestorationSize`
  is log2 of the unit size less 5, not the size in samples (in samples
  every frame with loop restoration decodes wrong, and some hang the
  video engine: the kernel logs a `vcn_unified_0` ring timeout and
  resets the ring); CDEF secondary
  strengths go as coded (3, not the specification's 4). ADR 0052.
- cros-codecs' AV1 parser (0.0.6) panics instead of erring on a set
  `obu_reserved_1bit`, an OBU without a size field in the low overhead
  format, an `obu_size` past the data, a tile group before any frame
  header, and frame headers with `buffer_removal_time`; `Av1Stream`
  checks each OBU's framing first (ADR 0051). Its
  `FrameHeaderObu::ref_frame_sign_bias` starts at `LAST_FRAME` (index
  0), unlike `order_hints`, which is indexed by reference frame name;
  its `Tile::mi_col_start`/`mi_col_end` hold row values. SVT-AV1 hangs
  on a 16x16 clip; 64x64 and up work.
- cros-codecs' H.265 parser rejects NAL unit types 48..=63 ("Invalid
  NaluType"), which H.265 leaves unspecified and Dolby Vision uses for
  RPUs (62): `HevcStream::push` skips them before parsing. Fixtures made
  with `add-dovi-record.py` carry a record but no RPUs, so they do not
  show this. Its H.264 parser likewise rejects the reserved and
  unspecified types 17, 18 and 22..=31; `H264Stream::push` skips them.
- jellyfin-ffmpeg's `tonemapx` and its libplacebo filter, both at
  BT.2390, differ by about 13 dB (luma PSNR) on the synthetic HDR clips
  (testsrc2 colours up to 10000 cd/m²): `tonemapx` is no reference for
  the GPU's tone mapping.
- PQ → PQ through libplacebo is not an identity either: it tone maps
  from the source's metadata peak to the target's assumed peak.
- x265 turns open GOP on by default: keyframes after the first are CRA
  pictures with RASL leading pictures unless `open-gop=0`; with few
  B-frames and short GOPs it may place no leading pictures at all (the
  HEVC fixtures pin settings that do).
- cros-codecs' H.265 parser (0.0.6, upstream main too) panics on a slice
  header with more than 32 entry points: wavefronts (x265's default) in
  4K pictures with 64-pixel CTUs have 33. The workspace builds a patched
  copy, `vendor/cros-codecs` (ADR 0075); check its FOXDEN.md before
  updating the crate. The small fixtures have few CTU rows, so only
  `hevc_wavefronts` (16-pixel CTUs) shows it.
- cros-codecs' `h265::Sps::max_dpb_size` is the level's maximum (up to
  16), not the stream's need; `HevcStream` sizes its DPB from
  `sps_max_dec_pic_buffering_minus1`.
- x264 at small sizes with `+ildct+ilme` codes MBAFF frames
  (`frame_mbs_only_flag` 0) rather than field pictures; the interlaced
  fixture checks the decline on the SPS.
- libplacebo leaves a frame whose colour system is unknown unconverted:
  between two such frames the picture passes through untouched, but
  target overlays are drawn as RGB straight into the YCbCr planes (an
  orange came out as Y 224, Cb 187, Cr 27). `pl_frames_infer` keeps the
  system unknown. `placebo_colour::repr` takes unspecified matrices as
  BT.601, as swscale does (and ffmpeg's `overlay` with it, at any size).
- Vulkan H.264 encode on RADV (Mesa 26.3) damages macroblock (0,0) of
  some P pictures, depending on content and QP: the top 16x8 of a P_L0
  16x16 macroblock is coded as if its prediction were black (decoded
  is about reference + source), while the rest of the macroblock and
  the bitstream are right; the damage then carries on by prediction.
  It is deterministic (an earlier note blaming concurrent GPU use was
  wrong) and follows from raw NV12 frames copied into the encoder's
  input, at constant QP as under VBR: a 128x192 input of four frames
  (IDR and three P) damages the last at 13 of QP 1-20. CAVLC,
  deblocking off, the rate control hints, a DPB barrier between
  encodes and the RADV_DEBUG memory switches change nothing; the
  validation layers (synchronization included) report nothing. HEVC
  is clean. ffmpeg 9.1's `h264_vulkan` damages the same macroblock
  (`testsrc2` at 128x192, `-rc_mode cqp -qp 7 -bf 0`, from frame 17),
  so it is not our usage; ffmpeg 7.1's and GStreamer 1.28's Vulkan
  encoders fail outright on this driver. More DPB slots move the
  damage to other frames without removing it. Cause: before VCN 5,
  RADV puts the H.264 colocated buffer in front of the reconstructed
  pictures without aligning their offsets to 256 bytes. Mesa MR 47259
  ("radv/video_enc: align recon pics on pre-VCN4", Cc mesa-stable)
  aligns them; built from that MR, RADV encodes the repro clean at
  every QP and ffmpeg's `testsrc2` case clean, and foxden-gpu's and
  foxden-media's GPU tests pass. Open until a released Mesa carries it:
  P16.9d.

## Channel mixing (foxden-audio `ChannelMixer`, P17.7a)
- swresample mixes float audio in f32 with the double matrix rounded to
  f32, summing an output's inputs in input order; but 5.1 (back or
  side) and 7.1 to stereo with a symmetric matrix (equal centre and LFE
  gains, no cross terms) go through `mix6to2`/`mix8to2`, which add
  centre and LFE first. The plain `-ac 2` and the Dave750, Nightmode and
  AC-4 pans all take that path; RFC 7845's do not (they cross the
  surrounds). Summing in another order differs in thousands of samples.
- `clev`/`slev` are float options: the -3 dB levels are `(float)M_SQRT1_2`
  widened again, while other rematrix gains use `M_SQRT1_2` in double.
- swresample normalises the `-ac` matrix only for integer output (or an
  integer internal format); float output keeps gains above 1.
- `pan` mixes in its input's sample format: on 16-bit sources (FLAC,
  PCM) ffmpeg mixes in int16 and wraps on loud passages. The native
  path mixes in f32 and does not.
- `-ac N` is a rematrix to `av_channel_layout_default(N)` (6 is 5.1
  with back surrounds), applied after the `-af` chain; for audio-only
  HLS Jellyfin passes `-ac` even after a downmix `pan`, where it changes
  nothing.

## Resampling (foxden-audio `Resampler`, P17.7b)
- jellyfin-ffmpeg resamples float audio with x86 SIMD that sums the
  taps in another order than swresample's C code: compare with the C
  path (`-cpuflags 0`) for bit-exactness, with a tolerance otherwise
  (1-2 float ulps).
- swresample's flush reflects the end before checking whether enough
  input came to start: an input shorter than the filter still gives
  output once the reflection makes up the difference (30 frames at
  44.1 kHz do, 20 do not).
- The float build's linear interpolation mixes precisions:
  `val += (v2 - val) * inv_src_incr * frac` takes a float difference,
  multiplies in double and rounds back to float.

## Audio transcoding (foxden-media `AudioTranscode`, P17.7d)
- ffmpeg mixes in two places: the `-af` filters (`pan`, `volume`) first,
  then swresample's rematrix for `-ac` together with `-ar`. swresample
  resamples before it rematrixes when `out_ch / in_ch - 1 <
  out_rate / in_rate - 1`, the channel ratio in integers (so a downmix
  usually resamples first, an upmix rematrixes first); the resampler
  then runs on that stage's channel count. Audio-only HLS arguments
  carry no `-af`: the downmix there is swresample's own.
- `-ss` counts from the file's start time (ffprobe's `start_time`), not
  from 0: -21 ms for AAC in Matroska (`CodecDelay` times the priming
  packet before 0), 0 for AAC in MP4 (the edit list hides the priming).
  The first packet's time is not the start time.
- ffmpeg places decoded audio with `av_rescale_delta`: each frame
  follows the previous one, clipped into the half-unit window its
  packet's rounded time allows, and placed afresh after a gap. With
  Matroska's millisecond times the position drifts within ±0.5 ms;
  matching it sample for sample needs the same clock (`SampleClock`)
  and the same first packet (seek where ffmpeg seeks).
- After a Matroska seek ffmpeg drops the blocks timed before the cue
  (AAC's priming in the first cluster), so its clock starts from the
  next packet; ours keeps the priming and lands up to 0.5 ms apart.
  Accepted: below the container's own precision.
- ffmpeg decodes from the packet holding the start (MP4 seeks to the
  sample), so an AAC transcode's first frame lacks its overlap: 44 dB
  against a clean cut in the test. Lossy sources are read from 200 ms
  earlier (`seek_time`), lossless ones from where ffmpeg seeks.
- jellyfin-ffmpeg's AAC packet times come from its input frames, which
  the resampler rescales from millisecond times: they wobble by a sample
  where ours count samples.
- ffmpeg's native AAC encoder distorts input above full scale (a 5.1
  downmix with Dave750 and a boost of 2 reaches +2.6 dBFS: 10.8 dB SNR
  for ffmpeg's encode, 57 dB for ours). Test signals for comparisons
  with ffmpeg's AAC stay below full scale after the mix.
- Seeking a lossy source must not clamp the time at 0: AAC in MP4 starts
  with its priming packet before time 0, and a decode that skips it has
  no overlap for the first real frame (about 450 silent samples).
  `seek_time` may return a negative time; both demuxers then start at
  the first packet.

- The audio codec harness's synthetic clips (ADR 0040) pass codecs
  that fail on real recordings; compare a real track's decode with
  jellyfin-ffmpeg's, block by block, before turning one on. Found on a
  real library (2026-12-18):
  - oxideav-ac3 0.0.12 and 0.0.13 (AC3 decoding was off with them;
    0.0.14 fixes it, on again 2026-12-26) decoded some broadcast
    AC3 frames exactly up to one block, then reads the rest of the
    frame out of step: samples at 10 to 40 times full scale until the
    next frame (ffmpeg reports no error, even with `-err_detect
    crccheck`). The block is one that switches coupling off after an
    earlier one (in the frame or the one before) had it on: each
    channel's `in_coupling` stays set, so `chbwcod` goes unread
    (OxideAV/oxideav-ac3 issue 23). Its trace switch
    `AC3_TRACE_BITPOS=1` shows the frame's bit position ending far
    from the frame's length. About one frame in ten seconds on one
    episode, one in three minutes on another. Checked on a whole
    broadcast episode (22 min of 5.1 with layout switches) against
    jellyfin-ffmpeg, frame by frame: 0.0.12 had 15 frames out of step
    (peaks 16 times full scale), 0.0.14 none (worst frame's error
    -50 dBFS RMS, the dither every decoder fills in its own way;
    37.6 dB overall, peaks equal). A real E-AC-3 track decodes the same
    with both (36 dB). Per-frame SNR misleads on quiet frames, where
    the dither is most of the signal: judge by the error's level.
  - oxideav-dts 0.0.3 decoded DTS and DTS-HD MA tracks (which declare
    a 24-bit source) about 30 dB too loud, clipped; 0.0.4 reconstructs
    every stream to one full scale and decodes two real tracks as
    ffmpeg does (93 to 108 dB, peaks equal).
- AC3 recorded from television switches layout mid-stream (5.1 for
  the programme, 2.0 for adverts or a dubbed part), so decoded frames
  need not have the probed channel count. `AudioTranscode` mixes each
  layout into the one output (the resampler's tail encoded first), as
  ffmpeg reconfigures its filters; refusing such frames failed every
  HLS segment from the switch on.

## HLS segments with encoded audio (foxden-media `AudioSegments`, P17.7e)
- Every segment request decodes and encodes on its own, yet the joined
  segments must equal one continuous encode. The frames lie on one grid
  for the whole file: frame k starts at output sample k·1024 from the
  file's start time (frame -1 is the priming, hidden by the edit list in
  fMP4, played in MPEG-TS). A segment carries the frames whose times
  fall in its window, as for copied audio.
- Each request transcodes from T0 = floor((k − 4)·1024 / L)·L samples,
  k the segment's first frame, four warm-up frames for the encoder's
  state, L = lcm(1024, out / gcd(in, out)): at a multiple of L the
  resampler's phase is 0 and whole input samples are consumed, so its
  output equals a continuous run's from there.
- Matroska's millisecond times put decoded frames up to half a
  millisecond off; `SampleGrid` snaps frames of the stream's frame length
  onto the first packet's position plus whole lengths, so every request
  sees the same samples.
- The native AAC decoder takes only mono or stereo AAC-LC
  (`is_plain_aac`); other AAC sources stay with ffmpeg
  (`AudioSegments::check`).
- The copied video keeps ffmpeg's `-tag:v:0` (`dvh1` for Dolby Vision
  clients, `hvc1` for HEVC): `video_arguments::hls_tag`, applied to the
  sample entry by `RemuxSource::open_job`.
- jellyfin-ffmpeg's continuous encode of an AAC source can be poor at
  the start (7 dB in a block), so a test relative to it hides damage
  there; the AAC case has an absolute floor too.

## Importing Jellyfin (foxden-import, Phase 18)
- `jellyfin.db` (EF Core on SQLite), as Jellyfin 10.11.11 writes it:
  GUIDs are uppercase "D" text (`2CC01668-0B93-...`), dates are UTC text
  `yyyy-MM-dd HH:mm:ss.FFFFFFF` with trailing zeros dropped
  (`...33.602159`), booleans 0/1, enums integers. Guids Jellyfin
  formats itself differ: `OwnerId` is lowercase, the `Data` JSON uses
  "N" (no dashes).
- The database runs in WAL mode. A clean shutdown leaves no `-wal`, but
  any reader (even read-only, even Python's `mode=ro`) creates
  `-wal`/`-shm` beside it; the importer reads a private copy, and
  one-off peeks at the fixture use `immutable=1`.
- The root folder (`AggregateFolder`) stores `<program data>/root` as
  Jellyfin saw it (`/config/root` in the container), unvirtualized; the
  importer takes the old program data path from it. `%AppDataPath%` is
  `<program data>/data`, `%MetadataPath%` the metadata folder
  (`system.xml` `MetadataPath`, else `<program data>/metadata`); both
  are replaced case-insensitively, as Jellyfin does.
- `__EFMigrationsHistory` lists schema and code migrations alike
  (`<yyyyMMddHHmmss>_<Name>`): 71 in 10.11.11. The importer requires the
  moves out of the legacy databases and refuses unknown names (a newer
  Jellyfin). Names, not ids, are compared: the development line has
  re-dated some (`MigrateRatingLevels`, `RecomputeSeriesPresentationKey`
  appear twice in one history).
- Jellyfin's development line (unstable builds after 10.11, version
  13.0.0) adds migrations `migration_history::DEVELOPMENT` lists. What
  it changes for the importer: playlist and collection members live in
  a `LinkedChildren` table (`ParentId`, `SortOrder`, `ChildId`,
  `ChildType`: 0 manual, 1 shortcut, 2 and 3 alternate versions) and no
  longer in `Data` (`StripEmbeddedLinkedChildren`); `OwnerId` and
  `PrimaryVersionId` are uppercase "D" GUIDs; `ExtraIds` is gone;
  `UserData` holds two or three rows per item and user (one per key),
  made to agree by `HarmonizeConflictingUserData`. Its builds of late
  2026 also store a track's artists as `Artist`/`AlbumArtist` people,
  and media stream fields that do not apply as NULL rather than 0.
- Its December 2026 builds let only administrators write user data
  through `POST /UserItems/{id}/UserData`, even their own
  (`RequestHelpers.AssertCanUpdateUser` returns `isAdministrator`), and
  empty a new collection again on its first refresh: the fixture script
  works around both under `--unstable`.
- Every 10.11 database has a `PLACEHOLDER` row
  (`00000000-0000-0000-0000-000000000001`) holding detached user data;
  it is not an item.
- In the fixture run, `GET /Shows/{id}/Episodes` answered no episodes
  for a series of plain `S01E01` files right after the scan; `/Items`
  with `includeItemTypes=Episode` lists them.
- Jellyfin's XML (configuration, `options.xml`) is .NET `XmlSerializer`
  output: a property is an element, a list a wrapper element with one
  child per item (`<string>`, `<MediaPathInfo>`), a null a missing
  element or `xsi:nil="true"` (`<EncoderPreset xsi:nil="true" />`), and
  every property is written. Without the target type a one-item list
  and a one-property object look the same, so
  `foxden_library::metadata::from_xml` reads by the type and guesses only
  for `deserialize_any` (lists when the items are primitives, several,
  or objects).
- Files Jellyfin writes only when saved (`branding.xml`, `metadata.xml`,
  `livetv.xml`, ...) may be missing; their defaults stay.
- Settings naming places on the old host go back to ours on import:
  `MetadataPath`, `CachePath`, `EncoderAppPath`/`EncoderAppPathDisplay`
  (the container's `/usr/lib/jellyfin-ffmpeg/ffmpeg`),
  `TranscodingTempPath`. Device paths (`VaapiDevice`) are kept.
- Library ids stored by Jellyfin equal `ItemId::from_key(CollectionFolder,
  "<program data>/root/default/<Name>")` computed here (the key is made
  relative to the program data folder), checked on the fixture. The
  Collections library's folder is `%AppDataPath%/collections` there and
  becomes our own collections folder.
- `Permissions` and `Preferences` keep rows with a NULL `UserId`:
  leftovers of earlier policy saves (EF owned collections), four times
  as many as the live ones in the fixture. Only rows with a user count;
  a permission without a row is not granted (`HasPermission`).
- Preference values are joined with `,` (`UserEntityExtensions.Delimiter`),
  not `|`; an empty string means no values, otherwise the split is kept
  as is (no trimming).
- `COPY ... FROM STDIN` writes identity columns, even `GENERATED
  ALWAYS` ones (`users.internal_id`), like `OVERRIDING SYSTEM VALUE`;
  `BulkInsert::commit` then moves every sequence past the rows, so new
  activity entries and users continue after Jellyfin's numbers.
- Display preferences come from three tables keyed by (user, item,
  client); `GetDisplayPreferences` takes `IndexBy` from
  `DisplayPreferences` (the one in `ItemDisplayPreferences` and its
  `ViewType` are not shown), sorting from `ItemDisplayPreferences`, and
  a missing part is the constructor's defaults.
- Session tokens (`Devices.AccessToken`) are stored hashed here
  (`foxden_db::token_hash`); hashing them on import keeps clients signed in.
  API keys are stored as issued, as Jellyfin does.
- Jellyfin's item tree differs from ours: a library's items hang under
  a `Folder` item for each media folder (a child of the root, and the
  items' `TopParentId`), listed in the `CollectionFolder`'s
  `PhysicalFolderIds` (`N`-format GUIDs in `Data`), and the
  `UserRootFolder` has no parent. A scan here puts items directly under
  the `CollectionFolder` (their top parent too) and the user root under
  the root, so the import leaves those folders out and relinks;
  ancestors are then computed from the parents (Jellyfin's `AncestorIds`
  also differ for that reason).
- `UserView` items are rows in Jellyfin (`%MetadataPath%/views/...`);
  here they are made on request and are not imported. The `PLACEHOLDER`
  item holds detached user data (P18.5).
- List columns (`Genres`, `Studios`, `Tags`, `Artists`, `AlbumArtists`,
  `ProductionLocations`) are `|`-joined and may end in a stray `|`
  (`"Fixture Studio|"`); empty parts are dropped.
- `Peoples.Id` is a random GUID, not the person's item id; credits take
  the id of the `Person` item of the same name (`foxden_core::person_id`
  when there is none). Directors' roles are stored as `""`.
- Jellyfin stores user data once per key of `GetUserDataKeys` (several
  rows per item); the key a scan here computes is always one of them,
  checked on the fixture. Numbers in keys and sort names are padded as
  .NET's `ToString("000")` pads them, the sign before the zeros (`-001`;
  Rust's `{:03}` gives `-01`): `dotnet_text::zero_padded`. An album takes
  its tracks' most common MusicBrainz album, release group and album
  artist ids (`SetProviderIdFromSongs`), so its key is
  `MusicAlbum-MusicBrainzReleaseGroup-…` as Jellyfin's.
- An item whose key changes (a rescan computing it anew, an edited
  provider id) takes its user data along, unless another item keeps the
  old key or the user has data in use at the new one (migration 0052,
  P36.6); before, the data was left detached and pruned 90 days on.
  Keys change for many items at once when an *arr manager rewrites its
  episode NFOs in a provider's new order (a second season continuing the
  first, episodes moved up or down by one) while the files keep their
  names; the NFO's numbers win, as in Jellyfin. The data must move per
  statement, not per row (migration 0053): moved row by row, an episode
  whose old key a renumbered neighbour now holds left its data there,
  and each episode showed the one before's. An old key stays only where
  an item that kept its key holds it. Jellyfin keeps data with the item
  id, so its data never moves.
- Item paths in Jellyfin's own folders (`/config/root/...`,
  `%AppDataPath%/collections`, `%MetadataPath%/People/...`) map to this
  server's program data folder (`JellyfinSource::target_paths`), so the
  stored ids, hashed relative to that folder, stay right.
- A scan here reuses stored probe facts when the file's size and
  modification time (microseconds, as PostgreSQL keeps them) and its
  sidecar list match. Jellyfin's `DateModified` is the file's
  `LastWriteTimeUtc` (100 ns), which truncates to the same microseconds;
  the sidecar list comes from `Data.SubtitleFiles` then `AudioFiles`.
  So an imported library is not probed again by its first scan.
- `KeyframeData.KeyframeTicks` is a JSON array in text (EF Core's
  primitive collection). External streams come first in
  `MediaStreamInfos` (`StreamIndex` 0 for the first sidecar).
- Item images: those in Jellyfin's metadata folder
  (`metadata/library/<xx>/<id>/`, the layout uploads use here too) are
  downloaded, uploaded, extracted or generated; the import copies them
  and marks them `Uploaded` so scans keep them. Images beside the media
  become `Folder` artwork; a remote URL not yet downloaded is kept as an
  NFO image is. `Blurhash` is UTF-8 text in a BLOB; `Id` is a GUID, so
  `rowid` gives the stored order. Order matters only within a type here
  (`image_index`).
- Chapter pictures in Jellyfin's metadata folder are copied into the
  item's chapters folder here under Jellyfin's names
  (`{DateModified ticks}_{start}.jpg`), but with the ticks rounded down
  to ten: Jellyfin's are 100 ns ticks, the date is kept in microseconds
  here, and the chapter task looks for the name its stored date gives
  (a picture under Jellyfin's exact name would be taken again and the
  copy deleted). A picture named for another date (an older file) keeps
  its name. Their rows keep Jellyfin's `ImageDateModified`; a picture missing on disk, or a row naming a file
  outside Jellyfin's folders (never copied), is noted and taken again.
  "Jellyfin's folders" means below its program data, configuration or
  metadata folder with no `.` or `..` part (`SourceFolders::holds`), for
  item, chapter and profile images alike; profile images go to
  `foxden_core::user_folder`, which gives names that cannot be folder
  names (`.`, `..`, invalid user names such as ones with `/`, over 255
  bytes) their id instead, with a note. Trickplay sets (`TrickplayInfos`) are imported,
  and their sheets in Jellyfin's data folder
  (`data/trickplay/<xx>/<id "D">/<width> - <W>x<H>/`) are copied under
  the item's id here (it changes when the media moved) in the trickplay
  folder (ADR 0071); sheets kept beside the media
  (`SaveTrickplayWithMedia`) are copied into it too and left where they
  are (the media folders are only read, ADR 0070), and a set with sheets
  in neither place is noted.
- Jellyfin's `UserData` holds one row per key of an item (provider ids,
  the item id, the series/album composite); they collapse onto the one
  `user_data_key` the item has here. Like Jellyfin's
  `GetUserDataInternal`, the row under the item's id (`N` format) wins,
  else the first stored; a row detached onto the placeholder is used only
  when the item has no live row. Rows detached onto the placeholder item
  (`00000000-...-0001`) are reattached when their `CustomDataKey` is an
  imported item's key, else dropped and counted.
- `LinkedChildren` in `BaseItems.Data`: playlists carry `ItemId`,
  collections often only `Path`; members resolve by id among imported
  items, else by the mapped path. Playlist owner, `OpenAccess` and
  `Shares` are in the same JSON; shares to unknown users are dropped.
- Importing with `--map` changes the ids of the moved media (ADR 0059
  amendment): look items up through `JellyfinImport::item_id`, not by
  Jellyfin's id. A movie's presentation key and an id-keyed item's user
  data key are its id, so they change with it.
- Jellyfin stores `MediaType` `Unknown` on folders, an empty `Role` for
  none, and no `DateLastRefreshed` on items whose NFO it read; the import
  stores none, none and the last-saved date, as a scan here would, so
  the first scan neither rewrites nor refreshes them. It also leaves out
  `Person` items nobody is credited as (Jellyfin keeps some for music
  artists; a scan here removes them).
- Scans keep an existing item's `date_created` (Jellyfin sets
  `DateCreated` once); feed an album's tracks in sort-name order when
  ranking its artists (Jellyfin reads children ordered by `SortName`);
  series grouping keys use the series' own metadata language, else the
  library's, else the server's `PreferredMetadataLanguage`.
- Library restrictions do not hide the playlists folder or playlists
  (search: playlists only):
  Jellyfin's playlists view is every user's, and which playlists a user
  sees is decided by owner, shares and open access.


## Trickplay frame pass (foxden-media `sample_point`, ADR 0062, P19.1b)

- A demuxed MP4 stream's `codec_private` is the whole sample entry; the
  decoder configuration (`avcC`, `hvcC`, `av1C`) is inside it
  (`remux_track::entry_config`). Matroska's is the configuration itself.
- The ffmpeg sampler learns each raw frame's time from `showinfo` lines
  on stderr (logged at `info`, before the frame is written): pair the
  n-th frame with the n-th line. Several widths come from one decode by
  stacking them (`split`, `scale`, `pad`, `vstack`) into one raw frame.
- ffmpeg (without `-copyts`) counts `showinfo` times and `-ss` from the
  file's start (`format.start_time`, often -21 ms with AAC priming or
  1.4 s in MPEG-TS); the keyframe index and the GPU path use stream
  times. `FfmpegFrameSampler.start_ticks` converts.
- The probe's keyframe times and ffmpeg's decoded keyframe times differ
  by rounding: match them within a millisecond, and seek to a point
  whose keyframe ffmpeg did not output. Match each frame as it arrives:
  keeping every keyframe's pictures of a film takes hundreds of MB.
- GPU and ffmpeg thumbnails of one picture differ by a mean of about 2.5
  per byte at the source size and 7 scaled down (libplacebo against
  swscale bicubic); another window's picture differs by 15 or more.
- The window count is ffmpeg's `fps` filter's: the duration over the
  interval rounded half up, not one per interval started (180.013 s at
  10 s keeps 18).

## Trickplay generation (foxden-api `trickplay_refresh`, `trickplay_queue`, P19.1c1)

- Jellyfin's `TrickplayOptions` that steer its ffmpeg command
  (`EnableHwAcceleration`, `EnableHwEncoding`, `EnableKeyFrameOnlyExtraction`,
  `ProcessThreads`, `ProcessPriority`, `Qscale`) are not read: pictures
  come from keyframes on the GPU when the startup probe found one, else
  from ffmpeg (ADR 0062). `Interval` (at least 1000), `WidthResolutions`,
  `TileWidth`, `TileHeight` and `JpegQuality` are.
- `ScanBehavior` `Blocking` is not followed: scans and refreshes queue
  their videos (`TrickplayQueue`) and finish; the worker runs beside the
  scheduled tasks (`run_scheduled_tasks`), one video at a time with the
  task (the queue's lock).
- As Jellyfin: `replace` (a full refresh with `regenerateTrickplay`)
  makes the sets even when the library has trickplay off; a set's row
  and width are the even width capped by the coded width, while the
  thumbnails keep the display aspect (SAR applied).
- Jellyfin's import of sheets found without a set records one thumbnail
  per sheet file and bandwidth over whole seconds (followed), and the
  configured width, which differs from the folder's for an odd width or
  a narrower video, so its pruning deletes the folder it imported; here
  the folder's width is recorded.
- A set is written into `<folder>.partial`, its row saved, then renamed
  into place: a refresh stopped between them leaves a row without sheets,
  which the next refresh makes again (sheets without a row would be
  imported with the wrong counts). The pruning after each refresh
  removes any folder without a stored set, leftover `.partial` folders
  included.
- The sheets are tiled and encoded on a blocking thread on both paths;
  the queue worker is its own tokio task. A cancelled task drops the
  ffmpeg run (killed) but a GPU sampling already started finishes on its
  thread.

## Trickplay upkeep (foxden-library `extracted_data`, foxden-api `copy_sets_from_media`, P19.1c2)

- Sets live only in the server's trickplay folder, whatever
  `SaveTrickplayWithMedia` says, lock or no lock (ADR 0070, 2026-12-25).
  A `<video>.trickplay` folder beside the media is read (a sheet the
  server's folder lacks is served from there) and copied in, never
  written, moved from, pruned or deleted (`trickplay_placement`).
- Jellyfin prunes extracted data when a refresh sees a new write time
  (`MetadataService`, `item.HasChanged`): both trickplay folders and the
  rows, for videos only. Here only the server's folder goes; the set
  beside the media is not the server's. Here the scan's probe planning flags
  `file_changed` for videos (write time only, as Jellyfin; a size change
  alone does not count, nor a time that cannot be read) and the scan
  prunes after saving. The change hook then queues the video, which gets
  new sets where its library extracts during scans.
- A removed item's rows go by cascade; its data-folder trickplay folder
  is removed by the scan that removed it. Items gone with a removed
  library (`remove_deleted_libraries`, by cascade) keep their folders,
  as only the folder ids are known there.
- The pruning does not take the trickplay lock: a set being made for
  the same video at that moment is saved after it and kept, made from
  the old file. The next change or a replace fixes it.
- Jellyfin's move (`MoveGeneratedTrickplayDataAsync`) moves sets either
  way; here "Migrate Trickplay Image Location" only copies a set with
  files beside the media into the server's folder, through
  `<folder>.partial` so a failed copy leaves the old set whole, and
  once: a set already in the server's folder is not copied again.
- The daily "Generate Trickplay Images" reads the libraries once and
  visits only videos in libraries with extraction on; the others' rows
  go in one statement (`TrickplayRepository::delete_items`) and only the
  videos that had rows lose their folders (a folder without a row there
  stays until the video is refreshed).
- Nothing is written, removed or moved in a trickplay folder that
  overlaps a library folder (`trickplay_refresh`'s check, with links
  resolved): `TrickplayPath` is checked on save, but a link made later
  or a hand-edited `storage.toml` would otherwise lead the writes into
  the media.
- `TrickplayPath` must also be apart from the cache, transcode, log,
  configuration and web folders, and hold neither data folder
  (`storage_routes::folder_problems`, audit 2026-12-27): the cache
  cleanup deletes files older than 30 days, the transcode folder is
  emptied at every start, and a backup takes `Config/` and `Data/` whole.
  A folder of its own inside the program data folder, like the default,
  is fine.

## Chapter pictures (P19.1d)

- Jellyfin's `ChapterInfo` DTO carries `ImagePath`, the server-side path
  of the picture; clients ignore it, but it is on the wire, so it is
  sent as Jellyfin does.
- The chapter image tag hashes the item's media path with the picture's
  write time, not the picture's path (`ChapterRepository.Map`).
- Chapter pictures are not listed by `/Items/{id}/Images`; they are only
  reachable by index through `Images/Chapter/{index}`, looked up in the
  chapter rows (`BaseItem.GetImageInfo`).
- A re-probe replaces the chapter rows; a picture is kept for the
  chapter at the same start (Jellyfin keeps them because the picture's
  file name holds the start and is found again on disk).
- Extraction (`chapter_image_refresh`) follows
  `ChapterManager.RefreshChapterImages`: the average chapter gap is the
  gaps' sum over the number of chapters (not gaps), so one chapter never
  gets a picture; chapters from the run time on are left alone; a
  picture is `{DateModified ticks}_{start ticks}.jpg` in the item's
  metadata folder's `chapters`, so a changed file gets new names; the
  first chapter at zero is taken 15 s in (or at the run time if
  shorter).
- Here every missing picture of a video is taken in one pass over the
  file (`foxden_media::chapter_pictures`, the trickplay sampler: the first
  keyframe within 10 s or before the next chapter, else the picture
  shown at the time; the video's display size), not one ffmpeg run per
  chapter with `thumbnail=n=24`. The pictures differ from Jellyfin's
  (keyframe, not the "most representative" of 24 frames); only their
  names and tags matter on the wire.
- Jellyfin's loop stops at the first failed chapter, leaving later
  chapters' links untouched; here links are decided for every chapter
  first, then the pictures taken, the first missing one ending the
  writes. A failed video goes into `chapter-failures.txt` (cache folder,
  `path + DateModified ticks`, `|`-separated, as Jellyfin's) and the task
  skips its extraction until the file changes. The file is written once,
  when a run ends (also a cancelled one).
- The daily task does not visit every video as Jellyfin's does: the
  database lists those with work (`ChapterPictureRepository`), a
  chapter before the run time without a picture or linked to one not
  named `{DateModified ticks}_{start}.jpg` in a library that extracts, or
  any link in one that does not. A picture deleted by hand while its
  link stays is therefore not taken again by the task until the file
  changes. Videos whose chapters are under a second apart on
  average, or that have no video stream, stay on the list and cost a
  folder listing a day.
- Jellyfin's `SaveChapters` also drops chapters past the run time; here
  only the picture columns are written.
- The scan-time path: Jellyfin's probe calls `RefreshChapterImages` with
  `ExtractChapterImagesDuringLibraryScan`; here the picture queue (the
  former trickplay queue) refreshes every queued video's chapter
  pictures, extracting only in such libraries, one sampling job at a time
  with trickplay.
- A file whose write time changed loses its chapters folder and the
  links (`clear_chapter_images`): the re-probe would otherwise keep links
  to the deleted pictures by start.
- The stored stream numbering counts sidecar streams first (Jellyfin
  10.11), so the samplers are given the video stream's position in the
  file (`file_position`), for trickplay and chapter pictures alike.
- A chapter refresh holds the picture lock from its listing of the
  folder to its deletions, so the task and the queue never work on one
  video's folder at once; leftover `.partial` files are deleted with the
  dead pictures. A removed item loses its chapters folder (Jellyfin
  deletes the whole metadata folder; here uploaded images and subtitles
  there are left).
- `DummyChapterDuration` (seconds, 0 off) gives a probed video without
  chapters one every duration, as many as fit whole in the run time
  (none past twelve hours: Jellyfin fails that probe). Chapters without a
  name or named like a time (.NET's `TimeSpan.TryParse`: a bare number
  counts as days up to 10675199, so a chapter named "3" becomes
  "Chapter 3" but "20240101" stays; the invariant culture's forms are
  followed, Jellyfin uses the server's culture) get the
  `ChapterNameValue` phrase in the server's `UICulture`. Both apply to
  every probe here (Jellyfin: refreshes in `Default` or `FullRefresh`
  mode, which every probe of a scan is).
- Opening the importer's fixture database (`testdata/jellyfin-10.11`)
  with sqlite, even read-only, leaves `-shm`/`-wal` files beside it,
  which fails `the_source_is_not_written`; copy it first.

## Server events (P19.2)

- `UserDataSaved` events include playback progress saves, which the
  WebSocket's `UserDataChanged` leaves out (as Jellyfin does); every
  user data save goes through `server_events::user_data_saved`, which
  does both. `PlaybackProgress` events come from client reports only,
  not from the server's automatic progress between them.
- A subscriber resuming after event `n` gets the kept events after it;
  `missed` is set when `n + 1` is older than the ring's oldest.
  Subscribing takes the hub's lock, so nothing published in between is
  lost or repeated.
- Numbers start at 1 again after a restart, so a resume from a number
  at or past the next one is `missed` too; a missed subscriber must
  resync from the API (a large scan or marking a whole series played can
  pass the 1024 kept events).
- Edits change items through `server_events::item_updated` (the
  `LibraryChanged` batch and `ItemUpdated`), never the notifier alone.
  `SessionEnd` is published where sessions end, not in the spawned
  activity logging, so it is never late. The startup wizard's user
  changes publish nothing: no plugin can be registered before it ends.
- Jellyfin's WebSocket middleware takes every upgrade on any path; it
  passes `/foxden/Events` on to its route (compare the path, ignoring case,
  after the base URL is stripped). The feed's extractors run before the
  handler, so a request that is not an upgrade fails there.
- Webhook reloads compare each webhook's stored row: an unchanged one
  keeps its task and queue (an unrelated edit must not reorder or repeat
  its events); the reload holds the targets' lock from the query to the
  swap, so two edits at once cannot leave a stale list. reqwest follows
  redirects by default, which would re-send the signed body elsewhere:
  the webhook client sets `Policy::none()`. `reqwest::Error`'s text
  holds the URL (webhook URLs often hold tokens): log `without_url()`.


## Guest links (foxden-api `guest_gate`, ADR 0066, P21.5)

- A guest token is refused everywhere except the routes in
  `guest_gate::RULES`. A route the guest player starts calling must be
  added there, or guests get 403. The rules are keyed by method and
  mounted path shape (parameter names left out), and find their item
  parameter by position, so a row whose path is mounted under another
  row's names still matches. HEAD is checked as GET.
- Never let guests add to the queue (`SetNewQueue`, `Queue`): the gate
  allows any item that is in the queue, so adding would open every item
  the creator can see.
- A gate check on a parameter must read it exactly as the handler does.
  Joining and splitting `Ids` let `Ids=a,a&Ids=a,a` through, while the
  handler takes repeated keys whole, skips what does not parse, and
  lists everything for an empty list. Query parameters naming another
  item (`mediaSourceId` on trickplay, `itemId` on the subtitle streams,
  which replaces the path's item) need checking too, not only the path.
- A guest's `AuthorizationInfo` carries the creator's user (for limits
  and access, without `IsAdministrator`) and `is_guest`. Code that shows or records a user must
  check `is_guest`: sessions take no user, and the socket refuses the
  listeners.
- The music bar is a lazy island and may hydrate after the SyncPlay bar
  has handed out the group's first entry (no player there yet, so its
  page opened). `sync_play_link` keeps the last queue and the pending
  entry for it. The music bar *claims* the pending entry only once its
  lookup shows a track. Taking it outright stole videos from the page's
  player and detached it.

## Device ids and sessions (audit, 2026-12-22)

- A token's device id is the device's, never the header's
  (`AuthorizationInfo::apply_device`). Sessions, remote control, transcode
  jobs (`kill_jobs` by device) and `CanAccessDevice` are keyed by it: a
  header value would let one user act as another user's device. Code that
  reads a `deviceId` from the query to pick jobs or sessions must do the
  same for non-administrators (`hls_call::own_device`,
  `DELETE /Videos/ActiveEncodings`). The universal audio route builds
  its requests itself (`universal_transcode::encoding_request`) and was
  missed until 2026-12-23: a new route that fills an `EncodingRequest`
  by hand needs the call too.
- Anything a client can repeat must not add up: a `<Name>Start` replaces
  the socket's subscription, a socket's queue is bounded
  (`session_sockets::QUEUE_LENGTH`, the socket is closed when full) and a
  user's sessions are capped (`MAX_SESSIONS_PER_USER`), as are a
  session's sockets (`MAX_SOCKETS_PER_SESSION`), the kept device
  capabilities and the SyncPlay queue (`MAX_QUEUE_LENGTH`).
- A session belongs to one user: its key and id include the user, so
  code that ends a user's sessions on a device calls
  `session_events::end_user_device_sessions`, not `end_device_sessions`
  (every user's, for a device deleted outright).
- The registry is read on every request and report: a session's large
  parts (capabilities, queue, the queue's items) are behind `Arc`s in
  `SharedSession`. Code that only reads a session takes a
  `SharedSession` (`get`, `all_shared`) and serializes it as it is;
  `all()` copies every session whole.
- A guest's session has no user but is not "everyone's": session lists
  and remote control check `SharedSession::guest_owner` before treating
  a user-less session as shared.
- The web client's session token lives in an HttpOnly cookie; a server
  route must not send the browser on to an `?api_key=` URL (proxy logs,
  history). A file the browser downloads comes through the web route,
  which calls the API in process and passes its answer on unread
  (`ApiClient::get_streamed`, with the browser's `Range` and cache
  validators): `/web/item/{id}/download`. Only "Copy stream URL" shows
  a token URL, because the user asks for one.

## Bugs fixed in the audit (2026-12-22)

- User data is read, changed and written whole (`UserDataRepository::save`),
  so two changes at once (a progress report and a favourite toggle) lost
  one. Every change takes the user's turn first
  (`AppState::user_data_changes`); a new writer of `user_data` must too.
- cros-codecs' `visible_rectangle` gives the visible *size* as `max`, not
  the end point, and does not check the crop offsets.
  `SourcePicture::visible_rect` works the rectangle out itself (checked;
  impossible offsets keep the whole frame, as ffmpeg does), and the
  vendored copy saturates (ADR 0075).
- AV1 and VP9 allow odd frame sizes; Vulkan's 4:2:0 images do not. Such
  video is left to ffmpeg (`GpuTranscode::check_source`, and the decoders
  refuse it too). H.264 and HEVC decoders check each picture's size
  against the session, as AV1 and VP9 did.
- SyncPlay's `RemoveFromPlaylist`: when the playing entry goes, the
  nearest earlier entry that stays plays. Jellyfin steps its index back
  by one, which is the wrong entry (or none) when earlier entries go too.
- A temporary file beside the one being written is named by
  `foxden_core::temporary_file::beside` (process id and a count): a name
  from the process id alone was shared by two writes of one file at once.
- Two renames of libraries to one name at once: the unique index stops
  the second, which is "name taken", not a 500.

## Outgoing requests and ffmpeg inputs (audit, 2026-12-22)

- URLs from media files (NFO image links) are fetched only from public
  addresses (`foxden_providers::public_addresses`): a resolver drops the
  private, loopback and link-local addresses a name resolves to, address
  literals and the scheme are checked, and so is every redirect. An
  administrator's URL (`RemoteImages/Download`) may name any address
  (`RemoteImageFetcher::fetch_trusted`). Tests against a local server use
  `RemoteImageFetcher::reaching_local_addresses`.
- Addresses in rustpiped's answers (pictures, chapter pictures,
  subtitle tracks, the HLS master's variants and audio) are used only
  when they are on the configured instance's origin (scheme, host and
  port: `foxden_providers::RustpipedOrigin`), as rustpiped proxies
  everything; its HTTP clients follow redirects only within the origin
  a request started at. An answer's "picture" that is not an http(s)
  address counts as none: a path there would be served as a file of
  this machine. A changed rustpiped address (another origin, or none)
  unlinks every user, as their keys were made for the old instance;
  their libraries stay for when they link again.
- An audio request for a Renard video (`/Audio/...`, the web player's
  audio-only mode, P37.1) reads what Renard's own players read in their
  audio-only mode: the DASH audio representation alone (no video
  segments are asked of `/x/dash`, so none are fetched from YouTube for
  it; with SABR, Renard's session still receives video), the HLS audio
  rendition alone (YouTube live), or the variant without pictures
  (Twitch's `audio_only`). That source has the audio at index 0 and no
  video stream. `VariantLimits::audio_only` comes from the job's
  `is_video_request`.
- reqwest reads `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY` unless the
  builder says `.no_proxy()`; through a proxy the proxy resolves the
  name and the public resolver is never asked. A client with
  `PublicResolver` must say `.no_proxy()` (the fetcher's test runs
  itself as a child with a proxy set, since the environment is the
  process's).
- A failed image fetch is not retried for ten minutes: a dead host would
  otherwise hold every page showing the image for the timeout. NFO
  URLs are anyone's, so one fetch runs per image path (others wait and
  take its copy), at most six download at once (a request waiting over
  20 s goes without), a `|` list is tried for its first three URLs, and
  a fetch ends within 60 s (30 s per URL).
- A remote ffmpeg input (rustpiped's HLS, its separate audio) gets
  `-protocol_whitelist http,https,tcp,tls,crypto,hls,httpproxy`, and
  `HlsMaster` refuses non-HTTP addresses: a playlist could otherwise name
  `file:` URLs. It also gets `-rw_timeout 30000000` (microseconds): a
  server that stops answering would otherwise hold the job forever.
  Local files are always given as `file:<path>`
  (`ffmpeg_input::local_file` where the path is a `Path`), the
  background jobs' included: a relative name such as `concat:a|b`
  would otherwise be read as a protocol.

- rustls 0.23.48 deprecated its *ring* provider ("no support for
  post-quantum algorithms"). Foxden keeps *ring* for its outgoing TLS
  (sign-in providers, webhooks, metadata fetches; sqlx and ldap3 use it
  too): each `ring::default_provider()` carries
  `#[expect(deprecated)]`. Decided 2026-12-26: aws-lc-rs would add
  post-quantum key exchange but a large C library and the OpenSSL
  licence. Revisit when rustls drops *ring*.

## Paths the server did not choose (audit, 2026-12-25)

- A path stored in the database or a configuration file may come from
  an import, a restored backup or a hand edit. Before deleting or
  serving it, check that it is below the folder the server writes such
  files to: uploaded item images below the item's metadata folder
  (`image_upload::delete_uploaded_file`), profile images below
  `<config>/users`, the splash screen only as
  `<data>/data/splashscreen-upload.<ext>` (only the file name is taken from
  `SplashscreenLocation`). `Path::starts_with` compares components but
  keeps `..`, so `image_upload::is_below` also refuses `..` parts.
- A user's folder is `foxden_core::user_folder`: the name when
  `is_folder_name` (a valid user name, at most 255 bytes, not `.` or
  `..`), else the id. The importer uses the same function and notes the
  users whose names fall back.
- Cleanups touch only the server's own folders: nothing sweeps the
  shared temporary folder, where another local user can create the
  folder or a link by any name.
- Uploads are raster images (`image_upload::raster_extension` reads the
  first bytes; the stored extension follows them). SVG is refused
  whatever type the client declares: served from the server's origin it
  could run script.
- A restore refuses an archive that expands past 16 GiB in one entry or
  100 times its own size in all (at least 1 GiB): first by the declared
  sizes, before anything is written, then by the bytes really written.
  The restored `encoding.toml` keeps the `EncoderAppPath` from before
  the restore, and a `TranscodingTempPath` that is no folder or that
  `transcode_folder::problems` refuses goes back to the default.

## Denkeeper connection (ADR 0081, Phase 33)

- Denkeeper serves Sonarr's `/api/v5` shape. Fields it does not know
  are left out of an answer, not sent as null: a missing `airDateUtc`
  means the air date is unknown (the episode counts as not aired), and
  `tvdbId`/`tmdbId` are 0 for none.
- A library series is found in Denkeeper through one of its episodes'
  `sonarr` provider id (the episode NFO's `<uniqueid type="sonarr">`,
  Denkeeper's own episode id), then `series?tvdbId=`, then the whole
  `/series` list matched on tmdb or imdb ids (Denkeeper has no filter
  for those). A series it does not have keeps the number check; an
  episode it does not list in a series it has is a numbering quirk and
  plays on.
- The key is a limited one (GET on series, episode, calendar, wanted,
  queue and `command/{id}`; POST `command` for searches only): a
  refused route answers an empty 403, a wrong key an empty 401.
- The page does not wait for Denkeeper: it gives the player island the
  question (`GapQuestion`: the route, the numbers' warning and the
  words), and the island asks `/foxden/Denkeeper/Episodes` when
  playback starts, showing the numbers' warning until the answer comes.
  At the end of the episode, autoplay waits at most 2 s for an answer
  not in yet, then the numbers decide. The route waits 3 s; a slower
  lookup goes on in a task of its own and fills the cache. Answers are
  kept a minute (series ten, an unknown series one), a failure 30 s per
  series, one lookup per series runs at a time, and all is forgotten
  when the settings are saved. The route takes only the episode's own
  season and the next (the ones the player asks about).
- The Denkeeper client has its own HTTP client, which follows no
  redirect: reqwest strips only `Authorization` and cookies on a
  redirect to another host, so `X-Api-Key` would go along, also from
  https to http. A 3xx is `DenkeeperError::Redirected`, which the
  settings page shows. Saving another scheme, host or port with the key
  left blank is refused: the stored key goes only to the server it was
  saved for.
- A search (`EpisodeSearch`) answers 201 with the command, or the same
  command when one for those episodes is already queued or running. It
  ends `completed` also when it grabbed nothing: only its message says
  how many it grabbed ("0 episode(s) grabbed"), so the count is read
  from the message's first word, and a message without one is just
  "ended". The card follows a search every 2 s for up to 3 minutes, and
  stops when the player leaves its page.
- `denkeeper.toml` holds the key. `/System/Configuration/{key}` serves
  only the named configurations it lists, so the file is not readable
  through it.

## Login throttle (foxden-auth `LoginThrottle`, audit 2026-12-23)

- The throttle's tables fill from anonymous requests (any JSON string as
  a user name, before the password check). Nothing in them may grow with
  the input: names over `foxden_core::MAX_USERNAME_BYTES` (1024) are
  never kept (the sign-in refuses them as unknown names, after the same
  fixed-hash check, counted against the address), accounts are kept as
  keyed hashes, forgotten entries are pruned at most once a minute
  whatever the size, and each table stops at `MAX_TRACKED` keys (the
  stalest tenth goes; when every key has a check under way, a new key
  gets 429 for a second). A failed login's log entry keeps at most that
  many bytes of the name tried.
- A check begun must end however the request does. Axum drops a
  handler's future when its client goes, at any `.await` (waiting for a
  hashing slot, a query), so a check is a `LoginAttempt` (from
  `user_checks::begin_login_attempt`) that releases it on drop. Ended by
  hand, a dropped request left its check counted, and its entry kept
  past pruning and eviction, for good (outside review, 2026-12-24).
  Quick Connect's wrong codes and wrong reset PINs are failed attempts
  too; a refusal without a check (an identity provider's) is
  `LoginThrottle::record_refusal`, which ends no other check.
- A throttle checked before the password must not let strangers lock
  the owner out. The account's wait (ten free failures, then at most
  10 s) skips the local network and addresses (by /64) that signed in
  to the account in the last 30 days, at most eight per account;
  those still wait as addresses. Only an `Ok` sign-in or password check
  adds trust (`record_login_result`), never a refusal for a disabled
  user or a schedule, which are answered before the password verdict
  counts. A password change or PIN reset ends the trust
  (`LoginThrottle::forget_trusted`), keeping only the client that changed
  its own password (it proved the old one and chose the new).
- Behind a reverse proxy not in `KnownProxies`, every client has the
  proxy's address: local, so the account's wait never applies, and one
  address throttle holds everybody back. Proxies must be listed.

## Security review (2026-12-13)

- `NetworkConfiguration.EnableRemoteAccess` and `RemoteIPFilter` act in
  `foxden_api::remote_access`, a layer on every path (Jellyfin's
  `IPBasedAccessValidationMiddleware`, 503). Storing a setting is not
  enforcing it: when a setting promises a restriction, look for the code
  that reads it.
- Permission policies (`Policy::Permission`) run the default handler too,
  as Jellyfin's `UserPermissionRequirement` derives from
  `DefaultAuthorizationRequirement`. Only its refusals count (remote
  access, schedules): unlike Jellyfin, administrators still need the
  permission. Stricter is kept wherever the API stays the same.
- The web client's forms are refused unless `Sec-Fetch-Site` says
  `same-origin` or `none` (`foxden_web::page_guard`); without it, the
  `Origin` must name the host the browser reached (a post with neither
  is refused). `SameSite=Lax` does not
  stop sibling subdomains or other ports of the same host, which count as
  the same site. The guard also sets the anti-framing and referrer
  headers on every page.
- A path built from a user's name needs more than `valid_file_name`: `..`
  passes it. Playlists turn names of dots into underscores, and
  `item_deletion::own_path` refuses any path with `..`.
- Image paths can come from NFOs in a library and name any file. The
  image route sends an unprocessed original only when its extension is an
  image type. Processed sizes are bounded by
  `foxden_images::image_size::MAX_PIXELS` (or the original's size), as the
  sizes come from anonymous requests.
- Web pages carry a `Content-Security-Policy` with a nonce
  (`foxden_web::page_nonce`): scripts and styles only from the server or
  with the page's nonce, `wasm-unsafe-eval` for the islands, inline
  `style` attributes allowed (the client sets many). Inline `<script>`
  and `<style>` need `nonce=use_nonce()`; Leptos's hydration script adds
  it itself. The nonce is an HMAC of the page (under a key made at
  start), so the same page keeps its `ETag` and a 304 stays right.
  `navigation.js` loads the islands of a page it swaps in itself (it is
  `'self'`), so no inline script is ever added after the page loads. There is no `form-action`: the OIDC sign-in form posts
  on to the identity provider.
- Cards share one "⋯" menu (`item_menu`, in the shell): each card's
  button carries `data-menu-*` (its id, played and favourite states,
  whether the group can play it) and navigation.js points the menu's
  forms at it before it opens. The popover anchors itself to the button
  that opened it. The buttons stay hidden until the script runs
  (`:root[data-script]`), since the forms have no action before that.
  A form in a menu in the shell must close the menu itself when sent in
  place: the swap only replaces `<main>`.
- The service worker empties its page cache whenever the sign-in page
  opens (sign-out, or a revoked or expired token sending the browser
  there), as cached pages carry the token their islands use. Pages that
  show other secrets (API keys, a webhook's new secret, guest links,
  sign-in providers) are `Cache-Control: private, no-store`
  (`page_shell::not_stored`), which the worker does not store either.
- The processed-image cache (`resized-images`) is named by the request,
  so anyone asking for many sizes would fill the disk: `CacheBudget`
  keeps it within 4 GiB, deleting the least recently used files (a read
  marks a file used at most daily) down to three quarters. Marking moves
  the file's time, so a processed image's `ETag` and `Last-Modified`
  come from its cache path and the original's date, never the file's.
- MKV attachments carry their own MIME type: active types (HTML, XML,
  SVG, scripts) are sent as `application/octet-stream`, always with
  `nosniff` and `Content-Security-Policy: sandbox`.
- A response made of a media file's bytes is typed only as audio or
  video (`file_response::served_type`; `/Items/{id}/File` also images
  other than SVG), else `application/octet-stream`: the client picks a
  stream's container (`stream.html?static=true`) and a library names
  its files, and Jellyfin's `MimeTypes` maps `.html`, `.svg` or `.mpp`
  to types a browser opens as a page of the server's origin.
  `physical_file`, `memory_file`, progressive transcodes,
  `/System/Logs/Log` and the image routes (`image_routes::respond`)
  always add `make_inert`; a new route sending file bytes must do both.
  An SVG original (an NFO or upload may name one) goes out as
  `application/octet-stream`, never `image/svg+xml`.
- Deleting a playlist is for its owner or an administrator
  (`Playlist.CanDelete`), not for content deletion permissions.
- Jellyfin leaves several session routes open to any user: remote
  control (`AssertCanControl` checks nothing), adding users to sessions,
  "now viewing" of any session, stopping any encoding. Here control
  follows the rules `GET /Sessions?controllableByUserId=` lists by
  (`remote_control::check_control`), and the others are limited to the
  caller's own sessions and devices, administrators excepted.
- Encoding jobs are stopped by play session only from the device that
  started them (`kill_jobs`, `HlsJobs::stop`): play session ids are
  shown in session lists.
- Sockets close when their session ends or their API key is revoked
  (`SessionSockets::close_session`, `close_token`); otherwise a
  signed-out user's socket keeps getting messages.
- Users who are not administrators read only the `branding` and
  `encoding` named configurations, the latter without paths
  (`hide_machine_details`).
- Read outside answers with `foxden_providers::BodyLimit`, never
  `Response::bytes()`: a chunked answer has no length to check first.
  Remote images stop at 32 MiB, remote subtitle tracks at 8 MiB,
  rustpiped answers at 16 MiB (OIDC has its own 1 MiB reader in foxden-auth).

## Streaming files with tokio

`tokio_util::io::ReaderStream::new` reads 4 KiB at a time, and every
read of a `tokio::fs::File` is a trip to the blocking thread pool:
serving a file that way managed 216 MB/s for 9 CPU seconds a GB. Build
file bodies with `file_response::body_from_reader` (256 KiB reads;
2.9 GB/s, 0.5 CPU seconds a GB).

## Background priority and tokio runtimes

A lowered thread cannot raise its nice value again without
privileges, so background work runs on threads made for it:
`foxden_os::background` (a runtime of its own) and
`thread_priority::run_lowered` (a scoped thread), never by lowering a
thread of the main runtime or its blocking pool. Sockets and pipes are
driven by the runtime that opened them: background work uses
`AppState::for_background` (the `background_database` pool), so a busy
lowered runtime never holds up the queries of requests. ffmpeg started
by a `Confinement` with `Priority::Background` (or from a background thread)
inherits nice 19. Most of a scan's CPU is async code (NFOs, comparing,
saving): lowering only its blocking parts moved 1.7 of 45 CPU seconds.

## ffmpeg's sandbox (Landlock)

Landlock confines the calling thread, for good, and what it starts:
`foxden_os::Confinement::spawn` starts each child from a thread made
for it, never from a runtime thread. A new ffmpeg input outside the
media's folder (a cache file, a font folder) must be added to its
confinement (`EncodingJob::confinement` for transcodes), or ffmpeg
fails to open it (exit 243, "Permission denied" in its log): tests that
give ffmpeg files elsewhere confine it the same way and catch that.
`FOXDEN_SANDBOX=off` is the users' way out, not a fix.
Devices are only read, except `/dev/null`, `/dev/shm` and the GPU's
nodes (`confinement::device_writes`): a driver that needs another node
written fails the same way; add it there. The server's own lock stays
at ABI 6, as later ABIs add only Unix socket resolving to the write
rights, which would keep the server from a database socket.
Only the parts of `/etc` that the loader, name lookups, TLS, fonts and
the GPU drivers read are open (`SYSTEM_READS`): the rest holds the
server's environment file with the database password. A driver or
library that reads another `/etc` file fails as above; add that file.
The child's environment is cleaned the same way (`kept_variable`: the
C library's, fontconfig's, TLS's, proxies' and the GPU drivers'
variables); a driver setting with another prefix must be added there.
The startup probes of the ffmpeg found (`-version`, `-filters`, the
runtime key check, `-h bsf=`) are not confined, as they read no media,
but start through `ffmpeg_binary::probe_command` with only `PATH` and
`LD_LIBRARY_PATH` (P35): a new probe of the binary goes through it too.
Write folders get only what regular files and folders need
(`confinement::folder_writes`), never `MakeSym`, `MakeFifo`,
`MakeSock`, the device rights or `Refer`: the server sends files from
the transcode folder, and a link planted there would hand out any file
the server reads (audit, 2026-12-25). The server side holds without
the sandbox too: whatever sends a file ffmpeg wrote opens it with
`file_response::open_ffmpeg_output` (or sends it with
`file_response::ffmpeg_output`), which refuses links and anything but
a regular file; `physical_file` follows links, as library files may be
linked in. A network input may connect only to ports 80, 443 and 53
and the ports its URLs and `http_proxy` name (`Confinement::with_network`);
an input on another port must be passed there.

## Socket options on axum's TCP listener

`ListenerExt::tap_io` would set `TCP_NODELAY`, but axum's own
`Connected` impl for `IncomingStream<TapIo<..>>` (for `L::Addr`)
collides with ours for `TcpConnection` (coherence cannot rule out
`SocketAddr` being `TcpConnection`): foxden-server wraps the listener
in `NoDelayListener` instead, with its own `Connected` impl.

## Connection limits (foxden-server `serve`, audit 2026-12-23)

- hyper-util's `auto` builder reads the first bytes (HTTP/1 or HTTP/2?)
  before HTTP/1's `header_read_timeout` starts, and hyper has no idle
  limit for HTTP/2 (keep-alive pings only find dead peers): a client
  sending nothing held a connection, and its share of the 1024, for
  ever. `serve` watches each connection's activity
  (`ConnectionActivity`): a request counts from the service call until
  its response body is sent or dropped (`TrackedBody`), and a
  connection idle for `IDLE_TIMEOUT` is closed gracefully, then dropped
  when still idle as long again (a GOAWAY's ping the peer never
  answers).
- A response with 101, or a successful extended CONNECT (WebSockets over
  HTTP/2), marks its connection upgraded: never idle, as the socket
  runs on it without a request of ours open.
- hyper-util's `GracefulShutdown` takes only its own sealed connection
  types, so `serve` stops connections itself (`drive`: the shutdown
  token, then `graceful_shutdown`) and waits for the `serving`
  semaphore to fill up again rather than for a watcher count.
- hyper resolves an HTTP/1.1 connection's future once it upgrades and
  hands the socket to the upgraded connection. The connection's places
  (the 1024 and the per-client cap) therefore live in the socket
  (`PermittedIo`), not in the task driving the future: dropped with
  the future, every WebSocket escaped both limits (audit, 2026-12-25).
  The shutdown waits on a second semaphore taken per driven connection,
  as open WebSockets do not end with it.
- HTTP/2 connections carry at most `MAX_HTTP2_STREAMS` (32) requests at
  once; hyper's default of 200 times the per-client cap let one client
  open thousands.
- Request bodies are wrapped in tower-http's `TimeoutBody`, which times
  each frame (reset after every one), not the whole body.
- The per-client cap keys IPv6 by /64: a single host can use any
  address of its network. Peers that are not public
  (`foxden_providers::public_addresses::is_public`) and the Unix socket
  are not counted, as proxies connect from there; tests count them
  with `CappedClients::All`.

## The server's own lock (ADR 0070)

The release server can write only below its own folders and start
programs only from system folders, ffmpeg's and its own
(foxden-server `server_lock`). Tests never run locked (the lock is
process-wide and one-way), so code that writes somewhere new, or
starts another program, passes the tests and fails in production with
"Permission denied": add the folder or program in `server_lock::lock`,
and check it on a running release server. Landlock rights are fixed at
`open`: descriptors opened before the lock (stdout, the journal) are
not affected.

- An exited ffmpeg's stderr can still be unread: the job waits only
  `READER_DRAIN` (2 s) for its reader, and a fast encode prints the
  progress worth trusting (past 10 s written) only in its last lines. The
  encode speed (ADR 0025) is therefore learned by the reader at the end of
  the log, not when ffmpeg exits; on a busy host the exit-time sample was
  often still empty.
- The lock is defence in depth: the server's code keeps off the media
  itself (no media deletion, no trickplay beside the media, folder
  settings checked), because tests, `FOXDEN_SANDBOX=off`, kernels
  without Landlock and other systems run unlocked. Never make a rule
  about the media depend on `process_lock::is_active`.
- A folder a setting names joins the write set only when the server
  writes there, and the setting is checked against the library folders
  when it is saved (`transcode_folder::problems`, storage's
  `folder_problems`): a setting naming a media folder would make it
  writable for the whole process. `MetadataPath` is not in the set
  (metadata always goes to `<data>/metadata`). The checks compare paths
  with links and `..` resolved as far as they exist
  (`foxden_library::folder_overlap`): a text `starts_with` lets a link,
  or a folder not made yet below one, through.
- Library folders must be absolute and apart from the server's folders
  (data, config, cache, log, transcode, trickplay; `VirtualFolders`
  with `with_server_folders`): a library inside the cache would be
  swept by the cache cleanup. The Collections library's folder is in
  the data folder; it is made with `VirtualFolders::insert`, which does
  not check, and deleting a collection leaves that folder out of the
  library folders it compares with.
- A write check (a probe file written and deleted) never goes into a
  library folder (`library::media_folders::holding`): `CachePath` and
  `MetadataPath` on save refuse library folders first (400), and
  `POST /Environment/ValidatePath` answers such a folder as not
  writable (500) without writing. An unlocked test server would
  otherwise leave a stray file in the media for the *arr manager to see.

## Per-request work (audit 2026-12-22)
- Users and item visibility are read from the database on every
  request, never cached: an administrator's change (a disabled user, a
  library taken away, a parental limit) applies to the next image or
  HLS segment. A user lookup is one primary-key query.
- Session activity: the user's name comes from the authorization
  already read, the device's custom name is read only when a session
  starts, and `last_activity_date` is written at most once a minute per
  user (kept in `SessionRegistry`; the database's own 60-second rule
  stays as the guard).
- The LAN (`LocalNetworkSubnets`) is parsed when the network
  configuration is loaded or saved (`ConfigStore::local_network`), not
  per request.
- Lists of ids (adding to a playlist, `CreatePlaylist`'s media type) are
  read in one query (`item_list::visible_items`), and `Ancestors` reads
  the stored ancestors at once; only folders, artists and genres among
  the ids run their own expansion query.
- Images are streamed from disk with their length; `GET /Items/{id}/Images`
  reads file sizes on a blocking thread.
- `/Items` keeps Jellyfin's unlimited `Limit`: clients list whole
  libraries with it.

## Transcode jobs and extraction memory (audit 2026-12-22)
- `TranscodeManager::start` counts its caller's request on the job; a
  caller dropped while waiting for the first output (a client giving
  up) ends that request through a guard, which arms the kill timer.
  Without it ffmpeg ran the whole file at full speed for nobody.
- Stops run as tasks of their own (`spawn_stop`), awaited by the
  caller: a dropped caller (an aborted seek request) cannot cut a stop
  short after the job left the list.
- Native subtitle extraction moves a picture (PGS) track past 4 MiB to
  a temporary file in the cache folder as it goes; keeping it is a
  rename. Text tracks stay in memory.
- Burn-in loads at most 256 MiB of attached fonts per playback, and
  skips `.partial` leftovers; attachments are copied in pieces.
- Superseded kill timers are separate sleeping tasks that exit at their
  deadline by the generation check; that is cheap and left as is.

## Stream limits and HLS job upkeep (audit 2026-12-25)
- The per-user limit counts jobs and open playbacks, and lets a stream
  it already counts go on. That is only safe while one stream (play
  session, device, item) has one job: a progressive output's name also
  holds the user agent and container, so a new progressive output
  stops the user's other progressive jobs of the same stream
  (`progressive_transcode::replace_earlier`); HLS restarts stop the
  play session's jobs already.
- `TranscodeManager` caps running ffmpeg jobs server wide (two per
  logical core, at least four; `with_encode_limit` in tests). A start
  waits up to 2 s for a place, so a seek's restart gets the one its old
  job frees; past that it is `TranscodeError::Busy`, answered 429 like
  the user limit.
- `JobFiles::Keep` (seek restarts, preset changes) kills ffmpeg at once;
  only `Delete` (the playback ends) asks it to quit with `q` and waits.
- A single-ffmpeg HLS job keeps its newest segment index
  (`TranscodingJob::newest_segment`): segment requests move it on by
  looking for the next file written since the job started, and list
  the transcode folder only for a job with none recorded. Do not go
  back to a folder listing per request: the folder is shared by every
  playback.
- `streaming.toml` is read at most every 5 s (and again after a save);
  the stream limit reads it on every segment request.
- Natively made playbacks (`HlsJobs`) idle out after 5 minutes without
  segment requests; pings and progress reports must call
  `HlsJobs::ping`, or a pause longer than that reopens the playback.
  Entries leaving the list are dropped after its lock is released, on a
  blocking thread.
- Subtitle answers made from local files are kept (16, 64 MiB at most)
  by file, file stamp and conversion (`ConvertedSubtitles`); remote
  tracks are fetched each time.

## GPU device and libplacebo (audit 2026-12-22)
- Every libplacebo device shares one process-wide `pl_cache` (64 MiB,
  `foxden_placebo_sys::cached_shaders` counts it): libplacebo keeps
  compiled shaders only in a cache, and a `PlaceboStage` is made per
  HLS segment, so without it each segment compiled every pass again.
- A dropped `TimelineSemaphore` waits for the value promised to it (5 s
  at most), not for the whole device: `vkDeviceWaitIdle` under the
  queue lock stalled every other job's submissions. Only a signal that
  does not come falls back to the device-wide wait.
- `VK_ERROR_DEVICE_LOST` (and libplacebo finding its GPU failed) moves
  `foxden_gpu::device_losses`; `SharedGpu` then opens the device again
  for the next segment, and segments holding the old `Arc` finish with
  it.
- Session memory prefers `DEVICE_LOCAL` types and buffers the host
  reads prefer `HOST_CACHED` (drivers list slower types first).
- Decode, render and encode each wait on the host per frame; a
  playback's second lane keeps the engines busy instead (see "GPU
  segment costs").

## GPU segment costs (measured 2026-12-23)
- `gpu_costs::segment_setup_and_frames` (ignored; run in release) on the
  development machine's integrated GPU, 1080p H.264 to H.264, 1 s
  segments: a segment's setup (libplacebo stage, encoder, target frame)
  is about 1.5 ms warm, 4 ms cold, against about 230 ms for its 24
  frames (about 105 fps). Keeping a stage per playback would save under
  1 %: not worth its lifetime problems (seeks, size changes, device
  loss) while the shader cache keeps compiled shaders.
- Per frame the wall time is roughly decode 4.4 ms, render 3.8 ms,
  encode 2.5 ms, each waited for. Two jobs at once get 2.2 times one
  job's frames a second (three, 2.4 times): a lone job leaves the
  engines idle while the host waits.
- Overlapping the stages inside one job gains less than that: when the
  decoder outputs into its DPB, the next picture's decode reads the
  picture being rendered as a reference while libplacebo holds it in
  its own layout, so decode(n+1) must wait for render(n). What is left
  to overlap is the encode with the next decode (about 1.3 times), and
  it needs decoded images used past the decoder's borrow.
- So a GPU playback makes the next segment ahead on a second
  `GpuTranscode` instead (`GpuSegmentLanes`, ADR 0078): about 2.2 times
  as fast for a client fetching back to back
  (`gpu_costs::read_ahead_lanes`). Requests wait for their segment
  without holding the playback's slot; a segment made ahead waits in
  memory, and the skipped ones go on a seek. Picture subtitle burn-in
  keeps one lane (its timeline is fed in segment order). Only a
  playback alone on the GPU reads ahead (`GpuPlaybacks`, 30 s window);
  a spare lane that fails to open, or fails a segment, lowers the
  playback's limit instead of failing the segment (ADR 0078 notes).
- The hardware encoder's output is byte-for-byte repeatable only while
  the GPU does nothing else: with other GPU tests running at once, the
  same segment came out with different sample sizes (same samples and
  timing). Tests compare timing (`gpu_segment_lanes::timing`), not
  bytes.
- Scoring an encode with ffmpeg's `psnr`, `ssim` or `libvmaf` pairs
  pictures by timestamp. Matroska stores milliseconds, so at 24 fps
  (41.67 ms) its pictures drift against a raw stream's exact times and
  some pair with their neighbours (a constant 30 dB where 42 was
  right); `setpts=N/24/TB` alone still rounds to the stream's 1/1000
  time base. Number them on a time base of one picture:
  `settb=1/24,setpts=N` on both inputs.
- The GPU encoders' quality level (`EncodeSettings::quality_level`)
  goes into the session parameters' create info and the session's
  first control command (`ENCODE_QUALITY_LEVEL` with the reset), as
  ffmpeg does; an encode with parameters made for another level is
  invalid. On RADV levels 0 and 1 make identical HEVC and AV1, and 2
  and 3 identical H.264.
- A playback alone on the GPU encodes H.264 and AV1 at level 2 (ADR
  0079), chosen per segment, but only for segments made ahead: a
  segment a request waits for (a start, a seek) is made at level 0,
  since level 2 makes it about 10 % later. The init segment holds the
  level-0 encoder's parameter sets and samples carry none, so a level
  whose encoder fails or whose parameter sets differ is dropped for
  level 0 (`QualityLevel::held_back`, shared by the playback's lanes),
  and a level-0 encoder writing other parameter sets than the init
  segment's fails its segment.
- A `GpuTranscode` keeps no GPU objects between segments, so an idle
  lane holds no GPU memory or encode session; GPU memory, session caps
  and device loss fail inside making a segment, never when a lane
  opens. Lane failures must be handled where segments are made
  (`LaneState::fail`), not only where a lane opens.
- Opening a lane from scratch re-probes the file (for Matroska without
  close enough Cues that walks every cluster header for the peak bit
  rate) and, with a text
  subtitle burnt in, reads the system's fonts and up to 256 MiB of
  attachments again. Spare lanes open from the first lane's
  `TranscodeParts` instead (probe and `FontFaces` shared through `Arc`;
  fontdb keeps attachment data in an `Arc`, so cloning the database
  copies no font bytes).
- Segment failures now arrive after the request that opened the
  playback, so a client retry can open a new `HlsJobs` entry for the
  same key before the failing request removes "its" entry:
  `HlsJobs::remove` takes the slot and removes only that one.
- `SharedGpu` keeps a failed device open for 30 s, then tries again:
  without a device there is nothing to lose, so waiting for a device
  loss to retry left GPU transcoding off until a restart.
- A GPU playback falls back to ffmpeg only before the GPU made any of
  it (`GpuFallbacks`, ADR 0078 notes): a client holds the GPU's fMP4
  init segment, whose parameter sets ffmpeg's segments do not match, and
  players need not follow an encoder change inside MPEG-TS. Remembered
  six hours, longer than `HlsJobs` keeps the source, as a paused client
  still holds that init segment. The failing request itself is answered
  by ffmpeg, so an init segment and segment 0 fetched together both end
  up with ffmpeg.

## Parser costs (audit 2026-12-22)
- Matroska: an attached file named twice (several `Attachments`
  elements over the same bytes) is read once (`AttachmentReading`, by
  data position), at most 128 MiB of image bytes are read per file, and
  cover bytes are moved into the picture, not copied.
- `EbmlReader` keeps the position of its last read: `stream_position`
  on a `BufReader<File>` asks the file, a system call per header.
- Ogg pages come out of the window read to find them, not read again;
  an MP4 sample past the end of the file is refused before its buffer
  is made.
- `BitrateBuckets::spread` keeps the steady share of a long span as a
  step (a difference array), with the same values per second as before;
  a crafted file's clusters spanning 48 hours each cost minutes.
- foxden-ass: tag parsing stops looking for `}` once none is left, and
  `\n` styles are resolved in two passes; a `\blur` past sigma 8 is
  three box blurs (within 8 of 255 of the Gaussian), so its cost no
  longer grows with the radius.
- `AssTrack` finds showing events through `EventTimeline` (events listed
  per span of time; one showing over many spans is looked at always),
  and keeps the layouts of showing events that do not change, per
  scale: while one event is animated every frame is drawn, and only it
  is laid out again. The cache holds layouts before collisions move
  them. The web canvas also keeps measured widths by font and text.

## Islands outlive their page (audit 2026-12-22)
- navigation.js swaps `main#content` without unmounting islands: their
  `on_cleanup` never runs and window listeners stay. A `VideoPlayer`
  therefore tears itself down on the first `foxden-leave` (`Player::leave`):
  the source and its buffers, the subtitle overlay and its fonts, the
  statistics poll, mpv, the SyncPlay link; it is `Idle` afterwards, which
  its key and remote-command handlers ignore. Every later page change
  sends `foxden-leave` to it again; `left` makes those no-ops.
- A listener added with `Closure::forget` keeps what it captures for the
  tab's life (wasm-bindgen's heap holds it). Listeners on page elements
  take the element from the event (`current_target`), not a capture;
  one on `document` is added once and looks its page up per event.

## Shutdown
- Scheduled tasks, the picture queue and subtitle extraction run on the
  background runtime, which the main runtime's end does not stop:
  `run_scheduled_tasks` waits for them (within the supervisor's grace)
  so an ffmpeg they run is killed and their results are written before
  the database closes. A task that panics fails its run (`run` catches
  it), as before it stayed running for good: it could not be started
  again and shutdown waited out the grace for it.
- `main` ends its runtime with `shutdown_timeout`: dropping it would
  wait without end for blocking work still running.

## Generated images after scans
- `refresh_dynamic_images` reads the members of every genre, music
  genre, playlist and locked collection before its loop: the genres'
  first four imaged items by one windowed query per kind of genre
  (`ItemRepository::genre_samples`, built on `ItemQuery`'s own joins,
  filters and order, so it picks what the query for one genre picks),
  and every playlist's links with their items by three queries. One
  item's refresh (`refresh_dynamic_image`, after a playlist edit) still
  reads its own. A collage is drawn only when its list of files
  changed; nothing is written otherwise.
