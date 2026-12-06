# Performance measurements

Benchmarks live in `crates/*/benches` (criterion). Run them with
`cargo bench -p <crate> --bench <name>`; database benchmarks need
`DATABASE_URL` (they create and drop their own database) and are skipped
without it. Record each run here with the machine it ran on.

## Library scan (`jf-library`, `benches/library_scan.rs`)

Three libraries, 5000 items of tiny files: 2000 movies in their own
folders (half with a `movie.nfo` naming a genre, a TMDb id and an actor),
50 series of 4 seasons of 10 episodes, 50 artists of 2 albums of 10 tracks.
The files are not real media, so every probe of a new file fails fast;
probing cost on real files is not in these numbers.

| Date       | Machine                       | First scan | Unchanged rescan |
|------------|-------------------------------|-----------:|-----------------:|
| 2026-12-04 | dev container, 2 CPUs, PG 19  | 1.35 s     | 1.17 s           |

The unchanged rescan writes no rows (asserted by the benchmark), but it
still walks every folder, builds every item, loads the stored items with
their lists and lets PostgreSQL compare every row; that is most of its
time. Candidates if a real library needs it: skip building and loading
folders whose mtime did not change, compare in Rust before sending rows.

## Statements per request (P8.x1)

`crates/jf-api/tests/query_counts.rs` runs sixteen list requests (`/Items`
in several forms, a playlist's items, latest, resume, next up, a series'
episodes, genres, studios, people, artists, search hints, suggestions,
playlist items, instant mix) with every DTO field, doubles the library
with a second batch of the same shape, and requires each request to run
the same number of SQL statements: no statement per item, series or
row. The counter (`tests/common/query_counter.rs`) counts sqlx's
`sqlx::query` tracing events on the test's current-thread runtime. Next
up was the one endpoint that grew (about 19 statements per series); it
now loads all the series' episodes and the user's data for them in two
statements and picks each series' next episode in memory, with the
ordering the per-series SQL had (nulls first ascending, last descending,
then the id).
