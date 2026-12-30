# Performance measurements

Benchmarks live in `crates/*/benches` (criterion). Run them with
`cargo bench -p <crate> --bench <name>`; database benchmarks need
`DATABASE_URL` (they create and drop their own database) and are skipped
without it. Record each run here with the machine it ran on.

## Library scan (`foxden-library`, `benches/library_scan.rs`)

Three libraries, 5000 items of tiny files: 2000 movies in their own
folders (half with a `movie.nfo` naming a genre, a TMDb id and an actor),
50 series of 4 seasons of 10 episodes, 50 artists of 2 albums of 10 tracks.
The files are not real media, so every probe of a new file fails fast;
probing cost on real files is not in these numbers.

| Date       | Machine                       | First scan | Unchanged rescan |
|------------|-------------------------------|-----------:|-----------------:|
| 2026-12-04 | dev container, 2 CPUs, PG 19  | 1.35 s     | 1.17 s           |
| 2026-12-07 | dev container, 2 CPUs, PG 19  | 1.44 s     | 1.25 s           |

`unchanged_rescan_side_by_side` (2026-12-07, same machine) scans the
three libraries at once with one shared `IoPermits` budget, as the
coordinator now does: 0.98 s median (1.14 s mean) against 1.25 s one
after another. It runs them in one task (`tokio::join!`); the
coordinator spawns a task per library, so on more cores the CPU-bound
build of each library also runs in parallel.

The unchanged rescan writes no rows (asserted by the benchmark), but it
still walks every folder, builds every item, loads the stored items with
their lists and lets PostgreSQL compare every row; that is most of its
time. Candidates if a real library needs it: skip building and loading
folders whose mtime did not change, compare in Rust before sending rows.

"Writes no rows" was not "touches no rows": `ON CONFLICT DO UPDATE ...
WHERE` locks every conflicting row even when its `WHERE` skips the
update, so each unchanged rescan locked every row of the item tables,
dirtying their pages and writing WAL (docs/pitfalls.md). Since
2026-12-23 the scan compares in Rust and sends only items that are new
or differ from their stored copy, and the ancestor statements filter out
rows already right before `ON CONFLICT`. WAL written by the benchmark's
three libraries' unchanged rescan (40,112 rows in the upserted tables),
summed over the scan's connections (`pg_stat_get_backend_wal`) after a
`CHECKPOINT`, four rescans each, on a laptop shared with other builds:

| | WAL per rescan | WAL records | full-page images | time |
|---|---:|---:|---:|---:|
| before | 2.2-6.7 MB | 13,190-40,688 | 189-558 | 2.2-6.8 s |
| after | 0 (24 kB on the first, 4 records) | 0 | 0 | 0.67-1.7 s |

The times are noisy (other builds ran alongside); the WAL is not.

Since the 2026-12-25 audit (not measured yet):
- The library monitor scans the changed top-level folders, not their
  library: an *arr import walks, loads and compares one series or movie
  folder, and the post-scan passes run only when it changed something.
  Those passes still look at the whole database. Measured (2026-12-25,
  `by_name_refresh::timing_on_a_large_library`, release build, laptop):
  on 40,000 movies with 30,000 people, 40 genres and 2,000 studios, a
  by-name refresh that finds every item takes 0.39 s (1.8 s the first
  time, creating 32,040), and the playlist, collection, linked folder
  and image passes 0.11 s together: about half a second per import that
  changed something. Limiting them to the names the scan touched would
  need the names each changed item had before, to find the ones no item
  uses any more; not worth it at this cost.
- The walk lists and looks up a whole folder in one blocking task (one
  `stat` per entry, links followed; loops told by device and inode, no
  `canonicalize`), and NFO write times come from the walk.
- NFOs are parsed on blocking threads as they are read; only the
  parsed metadata waits for the merge, which runs off the async workers.
- Sidecar candidates come from each folder's sorted folded stems (a
  binary search per video), and `versions::main_files` looks up each
  stem's starts instead of trying every pair.
- The built-in ignore patterns are split once; a fixed-length pattern
  is matched against the path's last segments only.
- A new sidecar beside an unchanged video probes the sidecar only.

## A large library end to end (Phase 24)

`scripts/measure-large-library.py --work DIR` (P24.1) writes a synthetic
media tree, runs the release server on a fresh database (`foxden_perf`)
and prints a report: the first scan's time and peak memory, then the
median and 95th percentile (10 runs) of the requests jellyfin-web and
foxden-web make and of foxden-web's pages, then an unchanged rescan.
`--scale` sizes it (1.0: 10k movies with NFOs, each with three genres,
a studio, a director and ten actors from 20k people; 400 series of 5
seasons of 24 episodes with casts; 1500 artists of 2 albums of 12
tracks: 94k media files, 120k items, 116k credits); five users get user
data written directly (a fifth of movies and tracks played, some
resumable and favourite, the first season's start watched in 30% of
series): 237k rows. Tiny files, so probes fail fast: probing real media
is not in these numbers.

Baseline, 2026-12-17, the GPU laptop (16 threads), PostgreSQL 19 in a
container, release build. First scan 33.9 s (peak memory 678 MiB);
unchanged rescan 19.8 s (786 MiB). Requests over 50 ms:

| Request | median ms | p95 ms |
|---|---:|---:|
| foxden-web home page | 1121 | 1365 |
| next up | 960 | 1315 |
| latest shows | 368 | 887 |
| music library page | 185 | 236 |
| movies, random order | 181 | 384 |
| shows library page | 178 | 250 |
| movies library page, deep | 166 | 186 |
| album artists | 155 | 188 |
| latest music | 154 | 192 |
| movies library page | 124 | 168 |
| series list | 110 | 244 |
| albums list | 80 | 82 |
| movie filters (`/Items/Filters`) | 73 | 75 |
| latest movies | 71 | 75 |
| movies, unplayed | 57 | 67 |
| resume | 57 | 61 |

Everything else (item pages, a season's episodes, an album's tracks,
search, genres, persons, people's items, filters2) answered in 5 to 53
ms; the floor of a trivial authenticated request was about 8 ms.

### Next Up (P24.2a)

960 ms to 74 ms (median; the home page 1121 ms to 286 ms). Three
causes, each measured with statement timings (`RUST_LOG=sqlx::query=debug`):
- Loading the 120 recently watched series' 14,400 episodes in full
  (lists, files, images) to pick one each: Next Up now loads outlines
  (`ItemRepository::episode_outlines`: numbers, names, flags, the episode
  data) and then only the chosen episodes. Without a total
  (`enableTotalRecordCount=false`, which every client's home page sends)
  the series go in batches, the page size first and doubling, until the
  page is filled.
- `item_get.sql` kept the order of the ids with `array_position`,
  quadratic: 460 ms for those 14,400 ids; now a join on `unnest ... WITH
  ORDINALITY`.
- The recently watched series query switched to a generic plan on its
  sixth run (pitfalls, "Query plans on large libraries"), 40 ms to 210
  ms; reshaped, 30 ms under either plan.

### Library filters by the library column (P24.2b)

Filtering a library's items through `item_ancestors` (an index probe
per candidate item) cost most list queries 30 to 60% of their time.
Every item stores its library (`top_parent_id`), so when every
ancestor a query names is a library (one lookup in `libraries`,
`known_libraries::fill`), the filter is `i.top_parent_id = ANY(..)`
instead. Medians before and after:

| Request | before ms | after ms |
|---|---:|---:|
| foxden-web home page | 286 | 154 |
| latest shows | 238 | 109 |
| latest music | 137 | 45 |
| movie filters | 97 | 49 |
| series list | 97 | 53 |
| albums list | 63 | 26 |
| music library page | 193 | 90 |
| shows library page | 160 | 90 |
| movies library page | 117 | 99 |
| album artists | 90 | 118 |

Album artists got slower: the artists used under a library are found by
checking all 39,000 album-artist links' items, and the plan with the
library column probes items once per link. Its fix (an artist at a
time, stopping at the first use) is the next sub-step.

### By-name lists (P24.2c)

A by-name list under a library (album artists, studios, genres, a
filter's values) kept the by-name items whose name is among the values
the library's items use, listing every use first (`clean_name IN
(SELECT ...)`: 39,000 album-artist links). It now asks, for each
by-name item, whether any item uses it, stopping at the first: album
artists 118 to 31 ms, studios 26 to 13 ms; the rest unchanged.

### Latest groups outlines (P24.2d)

Latest loaded every candidate in full (1,777 episodes for the shows'
row) to group them into 16; it now groups outlines
(`ItemRepository::outlines`, shared with Next Up) and loads only the
items it shows: latest shows 108 to 100 ms, latest music 47 to 41 ms.
What is left is the cutoff (48 ms): ranking series by their newest
unplayed episode reads every unplayed episode of the library, about a
microsecond each; doing better would take a stored per-series date
kept up to date on every play, not worth it at this size.

### foxden-web pages fetch together (P24.2e)

The library and item pages awaited their API calls one after another
(the shell, the folder or item, the listing, the filter dialog's
values, the name a listing is narrowed to, a playlist's tracks; an
item's sections, lists, playback target and theme media); the calls
that need nothing from each other now run together (`join!`), as the
home page's already did. Library pages 90-110 ms to 55-71 ms, item
pages 36-47 ms to 28-35 ms.

### Scans of libraries at once (P24.2f)

Profiling the unchanged rescan found the shows library failing with a
deadlock: the three libraries scan at once, and their batches upserted
shared genres and studios with `ON CONFLICT DO UPDATE ... WHERE`, which
locks every existing row it meets, in hash order. Values now go in
sorted with `DO NOTHING` (an `UPDATE` fixes the rare stale clean
value), people sorted by name. The unchanged rescan, all three
libraries completing: 8.9 s (19.8 s in the baseline); the value
inserts 2.1 s to 0.1 s of statement time.

### Measured again (P24.3)

The whole harness again after P24.2a-f, 2026-12-17, same machine. Its
libraries now take no pictures from the videos (screen grabber,
chapter images and trickplay off): the files are not real videos, and
the picture queue trying each one ran in the background through the
baseline's timings (about 40 ms an item, 58,000 videos). First scan 33.9
s to 14.3 s (peak memory 670 MiB); unchanged rescan 19.8 s to 10.6 s,
all three libraries completing (in the baseline the shows library may
already have failed on the deadlock P24.2f fixed). Medians in ms,
requests that took 30 ms or more either time:

| Request | baseline | now |
|---|---:|---:|
| foxden-web home page | 1121 | 174 |
| next up | 960 | 83 |
| latest shows | 368 | 98 |
| music library page | 185 | 62 |
| movies, random order | 181 | 27 |
| shows library page | 178 | 80 |
| movies library page, deep | 166 | 67 |
| album artists | 155 | 36 |
| latest music | 154 | 41 |
| movies library page | 124 | 68 |
| series list | 110 | 68 |
| albums list | 80 | 31 |
| movie filters (`/Items/Filters`) | 73 | 51 |
| latest movies | 71 | 34 |
| movies, unplayed | 57 | 44 |
| resume | 56 | 58 |
| artist page | 53 | 37 |
| movie page | 52 | 34 |
| movies favourites | 49 | 42 |
| series page | 47 | 38 |
| album page | 44 | 31 |
| studios | 44 | 16 |
| movies by name, deep page | 42 | 26 |
| season page | 37 | 31 |
| movies of a genre | 35 | 29 |
| movies by name, page 1 | 34 | 27 |
| search page | 26 | 31 |

What is left: the rescan's peak memory, 1324 MiB. A scan holds a whole
library twice (the items it built and the stored items, in full, to
compare), and the three libraries scan at once. Bounding it means
scanning libraries one after another or the scan working in chunks;
the user judged the peak acceptable for this size (2026-12-17), so
neither is done. Latest shows (98 ms) is its cutoff query, which
reads every unplayed episode (P24.2d).

## Foxden against Jellyfin (2026-12-29)

`scripts/compare-jellyfin.py` runs Foxden and Jellyfin 10.11.11 one
after the other on the same media, set up the same way through the API
(the wizard, an administrator, libraries with every internet fetcher,
trickplay and chapter images off, user data written through the API),
and times the same requests: the ones jellyfin-web makes for its home
screen, library pages, filters, search and item pages. Its docstring
says what each measure is. Jellyfin runs from the official image in
Podman without a network (`--network none`; the requests go through its
namespace), Foxden from the release binary in a systemd user scope;
CPU is each server's cgroup (the server and its ffmpeg), so Foxden's is
also given with PostgreSQL's, as Jellyfin's SQLite is in its own
process. Foxden's GPU was hidden, so both transcode with ffmpeg on the
CPU.

Run on the GPU laptop (16 threads, an AMD APU) at `--scale 0.25`: 2,500
movies, 102 series of 12,024 episodes, 9,000 tracks on 750 albums, all
synthetic (NFOs, one tiny valid MKV hard linked, tiny tagged FLACs),
plus 24 real 60 s 1080p H.264 + AAC clips for the scan's probing,
trickplay, PlaybackInfo, a direct stream and an HLS transcode to 720p
at 3 Mbit/s. Ten runs per request. "Before" is 8d65e6a3; "after" adds
0ea2029c, which fixed what the first run found (below), and the heap
trim of ADR 0084. Jellyfin was measured once.

| Measure | Foxden before | Foxden after | Jellyfin |
|---|---:|---:|---:|
| startup, s | 3.62 | 3.33 | 5.91 |
| idle memory after start, MiB | 65 | 67 | 357 |
| first scan: the scan task, s | 4.9 | 5.2 | 1200.3 |
| first scan: until all work it queued is done, s | 493.4 | 532.0 | 1200.6 |
| first scan: CPU s until then | 446.7 (+272.4 PostgreSQL) | 452.0 (+266.4 PostgreSQL) | 1177.7 |
| peak memory after the first scan, MiB | 483 | 450 | 594 |
| unchanged rescan, s | 1.0 | 1.0 | 39.0 |
| unchanged rescan, CPU s | 1.4 (+0.7 PostgreSQL) | 1.3 (+0.8 PostgreSQL) | 51.5 |
| user data marks through the API, s | 42.7 | 41.7 | 36.9 |
| home screen's five requests at once, median ms | 3558.3 | 121.5 | 4884.0 |
| the timed requests, CPU s | 2.2 (+51.9 PostgreSQL) | 1.9 (+5.3 PostgreSQL) | 431.2 |
| real clips: scan task, s | 0.2 | 0.2 | 3.3 |
| real clips: until all work it queued is done, s | 2.5 | 2.5 | 3.6 |
| real clips: CPU s until then | 2.9 (+0.3 PostgreSQL) | 2.9 (+0.2 PostgreSQL) | 6.0 |
| real clips: trickplay, s | 6.5 | 7.5 | 88.4 |
| real clips: trickplay, CPU s | 10.9 (+0.1 PostgreSQL) | 11.0 (+0.1 PostgreSQL) | 94.5 |
| poster resized to 300x450, median ms | 6.0 | 3.7 | 6.2 |
| PlaybackInfo, median ms | 23.1 | 6.0 | 10.5 |
| direct stream of a 60 s clip, MB/s | 906 | 1134 | 584 |
| transcode: first segment, s | 0.44 | 0.43 | 0.53 |
| transcode: all of 60 s, s | 4.0 | 2.4 | 2.6 |
| transcode: CPU per second of video | 0.37 | 0.36 | 0.39 |
| transcode again: first segment, s | 0.63 | 0.53 | 0.46 |
| idle memory at the end, MiB | 643 | 277 | 318 |
| idle memory a minute later, MiB | — | 334 | — |
| peak memory, MiB | 691 | 541 | 594 |

| API request, median ms (p95) | Foxden before | Foxden after | Jellyfin |
|---|---:|---:|---:|
| views | 17.4 (20.0) | 11.6 (12.5) | 16.8 (33.9) |
| resume | 9.6 (11.5) | 8.7 (10.0) | 98.0 (102.8) |
| next up | 56.0 (72.7) | 53.8 (57.8) | 173.3 (203.0) |
| latest movies | 297.6 (301.2) | 20.9 (23.0) | 169.8 (197.4) |
| latest shows | 3622.5 (3688.1) | 128.3 (134.0) | 4415.3 (5504.9) |
| latest music | 32.5 (33.3) | 22.4 (25.4) | 61.3 (66.6) |
| movies by name, page 1 | 19.3 (21.2) | 13.8 (15.6) | 6267.9 (6950.7) |
| movies by name, deep page | 19.2 (24.1) | 14.1 (16.0) | 4288.9 (4576.2) |
| movies by date added | 26.0 (29.4) | 20.1 (21.7) | 4376.5 (5084.7) |
| movies by rating | 19.0 (20.6) | 14.0 (16.6) | 5084.6 (6457.2) |
| movies random | 18.7 (21.2) | 13.1 (15.7) | 5763.8 (10570.8) |
| movies unplayed | 300.2 (311.8) | 17.0 (18.7) | 3444.4 (3702.4) |
| movies of a genre | 20.6 (22.0) | 13.1 (15.4) | 692.7 (705.4) |
| movies favourites | 61.2 (65.7) | 13.9 (15.4) | 240.3 (247.7) |
| movie filters | 23.5 (25.8) | 17.2 (19.3) | 2208.9 (2407.6) |
| movie filters2 | 9.3 (10.5) | 6.0 (7.8) | 32.4 (36.7) |
| series list | 50.3 (57.1) | 42.2 (45.8) | 245.9 (263.4) |
| albums list | 28.6 (30.2) | 22.0 (27.6) | 97.0 (125.6) |
| album artists | 33.1 (36.0) | 28.3 (30.8) | 160.3 (166.1) |
| genres | 12.3 (15.1) | 8.0 (9.0) | 25.9 (29.3) |
| studios | 23.4 (25.9) | 20.2 (21.2) | 35.2 (37.2) |
| persons | 8.5 (9.4) | 6.7 (7.7) | 51.9 (55.3) |
| search hints | 10.3 (13.0) | 6.1 (7.0) | 58.5 (60.1) |
| search items | 14.5 (17.0) | 9.2 (9.8) | 99.3 (104.4) |
| movie | 12.0 (14.7) | 9.5 (11.2) | 17.6 (18.9) |
| movie similar | 17.8 (20.1) | 10.9 (12.3) | 27.8 (29.2) |
| series | 14.2 (15.8) | 8.8 (9.5) | 20.7 (23.2) |
| seasons | 11.9 (13.7) | 9.0 (11.5) | 29.2 (31.0) |
| season episodes | 18.4 (23.1) | 11.5 (13.5) | 12.9 (13.9) |
| album tracks | 15.2 (18.8) | 8.5 (9.7) | 23.1 (27.4) |
| artist | 12.0 (14.2) | 7.7 (8.8) | 158.0 (258.9) |
| person | 6.7 (8.9) | 4.3 (4.9) | 40.7 (140.8) |
| person's items | 14.3 (17.3) | 8.9 (10.1) | 54.1 (59.1) |

What the first run found, fixed in 0ea2029c:
- Latest shows took 3.6 s and latest movies 0.3 s once user data
  existed: the filter hiding other users' libraries was an anti join
  that PostgreSQL thought dropped every row, so it scanned user data
  once per episode (`docs/pitfalls.md`, query plans). The home screen's
  five requests at once went from 3.6 s to 0.12 s with it.
- Every item lookup spent 1.5 to 2.5 ms planning an eight-table join;
  `item_get.sql` now fixes the join order (0.3 ms). Most item pages
  gained a few milliseconds, and PostgreSQL's CPU over the timed
  requests fell from 52 to 6 s.
- PlaybackInfo waited for its decision record's disk flush (23 ms; now
  6 ms, committed without `synchronous_commit`).
- Stopping a transcode answered after the 1.5 s its files wait before
  deletion; Jellyfin does not await that, nor now does Foxden (the full
  transcode, stop included, 4.0 s -> 2.4 s).

Reading the numbers:
- Jellyfin's first scan ends when its own scan task does (20 minutes
  here, mostly probing and saving 23,000 items one by one); Foxden's
  scan task takes 4 s and queues its intro detection (ADR 0031, which
  Jellyfin does not have built in) and other follow-up work, which is
  most of its 532 s and of the PostgreSQL CPU.
- Writing user data through the API (3,240 marks one request at a time)
  is about even; it is bound by the request and transaction per mark.
- Foxden's idle memory after the run (640 MiB) was mostly free memory
  glibc's malloc keeps in its per-thread arenas after the scan, not live
  data. Since ADR 0084 the server hands it back with `malloc_trim` once
  free memory grew 64 MiB: three runs with it idled at 277 to 317 MiB at
  the end (283 to 344 a minute later), with peaks of 483 to 583 MiB
  instead of 646 to 691. The trim ran twice in a whole run (426 -> 231
  and 584 -> 318 MiB resident); the other measures were as before.
- "Movies unplayed" measured 18 ms in one run and 169 to 202 ms in the
  next two, not because of the trim: the requests began right after
  3,240 user data writes, before autovacuum had analyzed the new
  `user_data` table, and without statistics the planner took it for 16
  rows and compared every movie with every row (170 ms; 23 ms once
  analyzed, about 30 s later). A server in use has its statistics, so
  the harness now waits for that analysis before its requests (Foxden
  only; a few seconds), and the Jellyfin importer analyzes before
  committing, so an imported server starts with them.
- Startup and other single measurements move by a second or more
  between runs (2.3 to 4.0 s for the same code); medians of ten runs
  move by a few percent.
- Synthetic media are small: real files make both scans slower, and
  probing real files dominates (Foxden probes natively, Jellyfin runs
  ffprobe per file).

## Resource use (Phase 25)

`scripts/measure-resources.py` (P25.1) runs the release server over a
real media folder (read only) and samples it every second while it
idles and while scripted clients play: PlaybackInfo, playback reports
every ten seconds, direct streams read at their bit rate after a 20
second head start, HLS segments fetched 30 seconds ahead. Each
scenario is sampled for 60 seconds after 10 to settle. Memory is the
server's own (resident and proportional); ffmpeg's is apart, and
PostgreSQL's is not counted. CPU is in percent of one core. Run
2026-12-17 on the GPU laptop (16 threads, an AMD APU sharing system
memory with its GPU) over 120 episodes (1080p H.264, about 5 Mbit/s,
AAC or FLAC audio) and 1057 FLAC tracks; transcodes go to 720p H.264
at 3 Mbit/s with AAC.

The scan took 97 s; the intro detection it queues (ADR 0031: ffmpeg
decodes the episodes' audio) ran 257 s more, at about half a core.

| Scenario | server RSS MiB | server CPU % | ffmpeg CPU % | ffmpeg RSS MiB | GPU busy % | GPU memory MiB | segment time |
|---|---:|---:|---:|---:|---:|---:|---|
| idle, just started (empty) | 82 | 0.0 | | | | | |
| idle, after the scan | 414 | 0.0 | | | | | |
| direct play, 1 video | 441 | 1.3 | | | | | |
| direct play, 4 videos | 447 | 4.8 | | | | | |
| direct play, 4 music tracks | 447 | 1.2 | | | | | |
| transcode, 1 video, GPU path | 529 | 9.2 | | | 7 | 198 | 0.82 s (max 1.08) |
| transcode, 3 videos, GPU path | 665 | 18.4 | | | 11 | 581 | 0.69 s (max 0.81) |
| transcode to AAC, 4 music tracks | 541 | 0.9 | | | | 7 | 0.01 s |
| idle, after all of the above | 541 | 0.0 | | | | 7 | |
| transcode, 1 video, ffmpeg | 60 | 2.0 | 1104 | 464 | | | 0.06 s (max 0.70) |
| transcode, 3 videos, ffmpeg | 82 | 3.9 | 1523 | 1292 | | | 0.08 s (max 3.07) |
| 120k items (Phase 24), idle after start | 82 | 0.0 | | | | | |
| 120k items, idle after browsing | 189 | 0.0 | | | | | |
| 120k items, idle after a rescan | 592 | 0.0 | | | | | |

(The ffmpeg rows ran on a restarted server with its Vulkan driver
hidden, hence its small own memory.)

What the numbers say:
- Idle costs nothing measurable in CPU; direct play about 1.2% of a
  core per stream (reading and sending the file).
- The GPU path makes each segment when it is asked for, in 0.7 to 0.8
  s, using a tenth of the GPU per stream and about 200 MiB of GPU
  memory per playback while it lasts.
- ffmpeg encodes ahead as fast as it can (throttling is off by
  default, as in Jellyfin), so for the first minutes a single
  transcode takes eleven cores and three take the whole machine; its
  segments are then ready long before they are asked for.
- The server keeps the memory its peaks needed: 82 MiB at start, 414
  after a scan of this library, 592 after a rescan of the large one,
  never returned while idle. Most of it is free memory glibc's malloc
  keeps in its per-thread arenas, not live data: after the same rescan
  of the large library, idle memory was 569 MiB with glibc's malloc,
  400 MiB with `MALLOC_ARENA_MAX=2` and 251 MiB with jemalloc
  (`LD_PRELOAD`, which returns freed memory after about ten seconds;
  its peak was 898 MiB against glibc's 825). The user chose to keep
  glibc's malloc (2026-12-17): no allocator change. Since 2026-12-29
  glibc's `malloc_trim` returns it (ADR 0084; Foxden against Jellyfin,
  above).

## Streamed files (P26.1)

Direct play, downloads, attachments, logs and progressive transcodes
stream a file through `ReaderStream`. Its default buffer is 4 KiB, and
each read of a `tokio::fs::File` is a trip to tokio's blocking thread
pool. Downloading one 1.4 GB episode three times from the page cache
over loopback, 2026-12-17, on the GPU laptop:

| Read size | throughput | server CPU (user + system) per GB |
|---|---:|---:|
| 4 KiB (before) | 216 MB/s | 8.9 s |
| 256 KiB | 2878 MB/s | 0.51 s |

P26.5 adds `POSIX_FADV_SEQUENTIAL` to these files (Linux doubles their
readahead window, for spinning disks with several streams); from the
page cache it changes nothing (2.8 GB/s, 0.52 CPU seconds a GB). Cold
reads from a spinning disk could not be measured here (NVMe, and
dropping the page cache needs root).

A 5 Mbit/s stream now costs the server about a third of a millisecond
of CPU a second. What is left is mostly the kernel copying the file
in and out (1.98 of the 2.22 s).

Item images (2026-12-23, not measured) are the most frequent request
(a library grid asks 50 to 100 at once, most 20 to 60 KB). Each took
about six trips to the blocking pool (the cache lookup, two `stat`s for
the date and the `ETag`, the open, another `stat`, the reads) and a
256 KiB read buffer. Now the lookup and one trip that opens and stats
the file and reads it whole when it is at most 1 MiB and the request is
not conditional (a 304 reads nothing); larger files stream with a
buffer of at most 256 KiB and never more than the file
(`image_routes::OpenedFile`).

## Background work at low priority (P26.2)

Scans, scheduled tasks and the picture queue run on a second tokio
runtime whose threads are at nice 19 (`foxden_os::background`), with
their own database pool; the ffmpeg they start inherits it. Measured
2026-12-17 with an unchanged rescan of the Phase 24 library (120k
items) while a client repeats a 100-movie list request, medians of
two runs each:

| Server CPUs | build | request median / p95 during the rescan | rescan |
|---|---|---:|---:|
| 2 (`taskset -c 0,1`) | before | 24 / 48-73 ms | 26.6-30.1 s |
| 2 | after | 21 / 24 ms | 27.5-28.3 s |
| all 16 | before | 22 / 53 ms | 8.9 s |
| all 16 | after | 20 / 45 ms | 9.5 s |

(The request takes 17-19 ms while idle.) On two cores 85% of the
rescan's CPU time now runs lowered (37 of 44 s), and the requests
during it nearly keep their idle times; on a machine with spare cores
nothing changes, the scan included.

Since the 2026-12-25 audit the same threads are also in the idle I/O
class (`ioprio_set`, Linux, ADR 0082; their ffmpeg inherits it). Nice
19 alone gave them best-effort level 7, which only BFQ tells apart:
mq-deadline, the usual scheduler for hard disks and SATA SSDs,
honours classes but not levels, so a scan's reads competed with streams
as equals; `none` and kyber (NVMe's default) ignore priorities, so
there nothing changes. Not measured yet. The trickplay and chapter samplers hand their pictures to the
lowered encoding thread through a channel of 16, so a slow encoder
holds ffmpeg back instead of piling raw frames up in memory.

## Background tasks remember what they did (2026-12-25 audit)

Daily and per-scan tasks no longer redo work for files that did not
change (not measured):
- Intro and credits detection keeps each episode's fingerprints
  (`episode_fingerprints`, ADR 0031): a season with one new episode
  decodes that episode, not all of them.
- Audio Normalization records a track it cannot measure by path and
  write time (`loudness_failures`, migration 0049); its album is then
  skipped instead of having every track decoded again each day. After
  30 days the track is tried again. An album whose value is gone (one of
  its tracks changed) still decodes every track: its value is gated over
  all their blocks at once (`EbuR128::loudness_global_multiple`), which
  the tracks' stored values cannot give, and the meters' blocks are not
  kept.
- Extract Chapter Images asks the database which videos have chapter
  work (`ChapterPictureRepository`): in libraries that extract, a
  chapter without a picture named for the file as it is; elsewhere, a
  link to drop. Before, it loaded every video with its media and library
  and listed its folder. The failures file is written once a run.
- BlurHashes of large JPEGs come from a reduced decode (an eighth, a
  quarter or a half, from the DCT blocks; `zune-jpeg`), their size
  from the header.

## Build optimisation (Phase 27)

The Phase 24 library (94,000 files, 120k items) run twice for each
build, alternating, on the GPU laptop (16 threads), and the Phase 25
harness on real media. Server CPU times come from `/proc` (the harness
now reports them per part, and `--rescans N`); wall times on a desktop
move with whatever else runs.

| | release as was | fat LTO, 1 codegen unit | LTO + PGO |
|---|---:|---:|---:|
| first scan, server CPU | 56.2 / 54.3 s | 47.1 / 48.4 s | 43.9 / 43.7 s |
| unchanged rescan (median of 3), wall | 10.9 / 11.1 s | 11.2 / 10.2 s | 9.7 / 9.5 s |
| unchanged rescan, server CPU | 74.6 / 75.1 s | 55.0 / 72.9 s | 60.0 / 55.2 s |
| 45 requests, geometric mean of medians | 23.6 / 25.1 ms | 24.1 / 23.0 ms | 23.7 / 22.4 ms |
| 4 music transcodes, server CPU | 0.8% | 0.7% | 0.7% |
| binary | 163 MB | 97 MB | 86 MB |
| rebuild after a change in foxden-api | 1m35 | 7m44 | 10m + training |

Requests, streaming and transcodes do not move: their time is
PostgreSQL's, the kernel's and ffmpeg's. Scans, which are our own CPU
work, gain 13% with LTO and 20% with PGO on top (trained on the same
library and real-media playback; the instrumented server's rescan took
63 s against 11). User decision: LTO in `[profile.release]`, no PGO.

The real-media first scan also showed that it reads every Matroska file
in full once the files are not in the page cache (108 s warm, 313 s
cold, 500 MB/s of reads): the embedded subtitle extraction of ADR 0021,
not the probe (about 1% of a file). Phase 28 moves it off the scan.

## Subtitle extraction (Phase 28)

P28.1 queues the extraction for a background worker: the same cold
first scan (files dropped from the page cache) took 14.4 s instead of
313 s, and the worker filled the subtitle caches while intro detection
ran. P28.2 reads mkvmerge files' subtitles through their Cues. Over the
120 episodes of the real-media library, each read cold, cued against a
full walk:

| files | read through the Cues | walked |
|---|---:|---:|
| 96 written by mkvmerge (cues per subtitle block) | 823 MB, 17 s | 108 GB, 312 s |
| 24 written by mkvmerge 3.2 (no subtitle cues) | walked | 33 GB, 93 s |

The packets were identical in every file.

## Statements per request (P8.x1)

`crates/foxden-api/tests/integration/query_counts.rs` runs sixteen list requests (`/Items`
in several forms, a playlist's items, latest, resume, next up, a series'
episodes, genres, studios, people, artists, search hints, suggestions,
playlist items, instant mix) with every DTO field, doubles the library
with a second batch of the same shape, and requires each request to run
the same number of SQL statements: no statement per item, series or
row. The counter (`tests/integration/common/query_counter.rs`) counts sqlx's
`sqlx::query` tracing events on the test's current-thread runtime. Next
up was the one endpoint that grew (about 19 statements per series); it
now loads all the series' episodes and the user's data for them in two
statements and picks each series' next episode in memory, with the
ordering the per-series SQL had (nulls first ascending, last descending,
then the id).

Lookups before a list's own query (audit, 2026-12-25): the parent, the
root folder and the visibility checks loaded whole items with every list
in a snapshot, about 20 statements before the page on `/Items`, latest,
next up, resume and the user views, and 8 to 10 for each image request.
They now read ids (`query_ids`) or items without lists outside a
snapshot (`query_items`): an anonymous image request runs 4 statements
(`query_counts::an_image_request_reads_its_item_once`).

## Query plans (P8.x2)

`crates/foxden-db/tests/integration/explain_review.rs` (ignored; run with
`cargo test -p foxden-db --test integration explain_review -- --ignored --nocapture`)
builds a library the size of the scan benchmark (2000 movies, 50 series
of 4 seasons of 10 episodes, 50 artists of 2 albums of 10 tracks, user
data on every tenth movie), runs `ANALYZE`, and prints
`EXPLAIN (ANALYZE, BUFFERS)` of the list, search and descendant queries
through `ItemRepository::explain` and `explain_descendant_counts` (the
real SQL and binds).

| Query (2026-12-05, dev container, PG 19) | Execution | Access path |
|---|---:|---|
| movies by name, first page of 100 | 1.7 ms | ancestors index, top-N sort |
| movies by name, page 15 | 1.8 ms | same, full sort of 2000 |
| movies, restricted user (one library, max rating) | 1.4 ms | `items_library_kind` |
| movies of a genre | 0.7 ms | value links index, then items by key |
| latest movies | 1.2 ms | ancestors index, top-N sort |
| resume (movies and episodes) | 1.3 ms | seq scan of items, hash join user data |
| search "film 12" | 0.9 ms | seq scan of items |
| a series' episodes | 0.1 ms | `items_series_order` |
| next up: episodes of all 50 series | 2.6 ms | ancestors index |
| a library's children | 0.9 ms | `items_parent` |
| descendant counts of 50 series | < 2 ms | ancestors index, hash join items |

No index changed: every query is a few milliseconds at this size and
uses the expected index or a cheap scan. The playlist and collection
visibility subqueries are never executed for other kinds. Candidates if
a much larger library shows the need, with a plan as evidence: a
`pg_trgm` index for search (today a scan of the item names), and
resume driven from the user's resumable `user_data` rows instead of a
scan of items (done: "User data filters" and "Pages read in index
order" below).

Search terms of one or two letters (2026-12-25 audit, P1#9): `pg_trgm`
pads words, so a two-letter term ("fi") still finds its candidates in
`items_clean_name_trgm` (34 ms here, nearly all of it counting and
ordering the 2,000 matches). One letter gives no trigram and scans the
items (7 ms here), but it matches most of them, so an index would read
nearly as much. Left as is.

## User data filters (2026-12-19)

`IsResumable`, `IsFavorite`, `IsPlayed` and `IsFavoriteOrLiked` were
written as `coalesce(...) = $n`, so PostgreSQL could not tell that only
items with a user data row match: it scanned every item of the kinds
asked and hash-joined all user data. Asking for true now writes the
bare condition (`ud.playback_position_ticks > 0`), which lets it start
from the user's rows in `user_data_resume` or `user_data_favorites`.
On the Phase 24 database (121k items, 237k user data rows; a user with
958 resumable and 2181 favourite rows), movies and episodes, 12 by date
played, warm, `EXPLAIN ANALYZE`: resume 460 to 18 ms; favourites 460 to
258 ms (the planner still hash-joins the 58k items for 2k favourites).

## Uncounted pages (2026-12-20)

The page query always selected `count(*) OVER ()`, which makes
PostgreSQL read every match before the `LIMIT`, even where a sorted
index could stop at the end of the page. It is now selected only when
the total is asked for: not for `enableTotalRecordCount=false` (latest,
resume, next up, suggestions and the other home-screen rows), nor for
the id-only queries (`query_ids`, outlines). The 16 newest items of a
kind, on the Phase 24 database, warm: episodes (48k) 244 to 1.5 ms,
tracks (36k) 79 to 2.4 ms, movies (10k) 8.3 to 0.2 ms. The counted
queries of the P8.x2 review are unchanged.

## Pages read in index order (2026-12-23)

Three things kept a sorted page from walking an index and stopping at
its end; `explain_resume_and_kind_wide_sorts` in
`crates/foxden-db/tests/integration/explain_review.rs` (ignored, run as
the P8.x2 review) shows each, on the scan benchmark's library with one
user who started every movie and episode (4000 resumable rows, a
twentieth without a date played) beside 20 users who played everything
(113k user data rows):

- PostgreSQL uses an index's order only when the `NULLS` placement is
  the same, whatever the column's constraint. Continue Watching sorts
  `last_played_date DESC NULLS LAST`, and `user_data_resume` was
  `DESC` (nulls first): migration 0047 builds it `DESC NULLS LAST`.
- Keys that are never NULL (sort name, name, date added, the folder
  flag, the coalesced per-user keys) are sorted with the plain
  direction, which the default-order `items_kind_sort_name` and
  `items_kind_date_created` match; `ASC NULLS FIRST` did not.
- One item kind is written `i.kind = $n`: with `i.kind = ANY($n)` the
  planner never takes those indexes in order, even for one kind.

| Query (warm, `EXPLAIN ANALYZE`) | Before | After |
|---|---:|---|
| resume, 12 by date played | 132 ms: every resumable row joined, top-N sort | 0.8 ms: `user_data_resume` in order, 13 rows read |
| movies of every library by name, 100 | 25 ms: `items_library_kind`, top-N sort of 2000 | 2.7 ms: `items_kind_sort_name` in order, 101 rows read |
| latest episodes of every library, 16 | 25 ms: `items_library_kind`, top-N sort of 2000 | 0.5 ms: `items_kind_date_created` in order, 17 rows read |

The sort-name and date fixes need both changes: with `i.kind = $n` and
`NULLS FIRST` the plans stayed as before. Pages under one library
(`top_parent_id`) and counted pages read every match as before (pages
by date added under one library: "Sorted pages under a library" below).

## Lists loaded for the fields asked (2026-12-23)

Every item load read the item's credits, provider ids, genres, studios,
tags and images, whatever the request's `Fields`, and the related items
of a page (series, seasons, albums, display parents, the credited
people's items) were loaded the same way only for their names and
images: a home row or a grid of 100 read thousands of credit rows nobody
was shown. `ItemQuery::lists` and `ItemRepository::get_many_with` take
an `ItemLists`: the item list routes (`/Items`, resume, latest, next up,
upcoming, a series' seasons and episodes, similar items, and since a
follow-up the same day instant mixes, playlist entries, the genre,
studio and artist lists, and years) load it from
`DtoOptions::item_lists` (credits for `People`, provider ids for
`ProviderIds`, genres, studios and tags for theirs; artists, which every
music DTO shows, and images always), and related items without credits
or provider ids (studios only for `SeriesStudio`). A page without those
fields runs two statements fewer, its related items two fewer again.
Everything else (a play command's instant mix, single items) loads every
list: an item loaded without one must never
be saved, as saving makes the stored lists match the item's.

## Sorted pages under a library (2026-12-25)

From the fifth audit's database findings; not measured yet (no plan in
hand), so each change is built on the rules above, not on a timing:

- Latest under one library (jellyfin-web asks per library, without item
  kinds) wrote `i.top_parent_id = ANY(..)` of one library, and no index
  gave the library's items by date added: every item was read and
  sorted for 16. One library is now written `= $n`, and
  `items_library_date_created` (migration 0048) gives them newest first.
  Latest over several libraries, and the grouped rows' cutoff (P24.2d),
  still read every match.
- A user's rows newest played first: `user_data_played_date` (user,
  `last_played_date DESC NULLS LAST`, the sort's order). A page sorted by
  date played walks it only when a filter drops items without user data
  (`IsPlayed=true`, favourites): otherwise every candidate item is
  joined. `PlayCount` sorts `coalesce(ud.play_count, 0)` and has no index.
  Measured (explain_review, 4,000 videos, no total count): either sort
  takes about 80 ms against 2 ms by name, all of it reading and joining
  every match. Left as is: the pages that sort so are library tabs, which
  ask for the total (`count(*) OVER ()` reads every match anyway), and
  the uncounted rows clients show (recently played) filter on `IsPlayed`.
- Next Up's recently played series start from the user's played rows
  (that index) and, when every folder asked for is a library, check each
  episode's `top_parent_id` instead of an ancestor probe per episode. The
  series' episodes are found by `series_id` (`items_series_order`), not
  through `item_ancestors`.
- `Album`, `Artist`, `AlbumArtist`, `Studio` and `VideoBitRate` sorts
  join their value (`sort_spec::sort_join`) instead of a subquery per
  candidate row. The first artist, album artist or studio is one pass
  over that kind's links (`DISTINCT ON` by position), whatever the
  page: cheaper for the songs list (every track of a library), about the
  same for a few thousand albums.

## Web client requests (2026-12-25)

Not measured; what changed in the requests a page makes:

- The WASM package is served below `web/pkg/<version>/`, the version a
  hash of its files read once at start (`WasmPackage`), as `immutable`
  for a year, and `web-build` writes Brotli and gzip copies next to
  each file, which the server sends instead. The service worker keeps it cache-first per version,
  and returns every response before it stores a copy.
- A page's own API calls share one authentication (`PageAuth`, by
  credentials): a page of six calls looks the token up once, not six
  times. A token revoked mid-page still works for the rest of that page.
- The home page reads its sections from the shell's display
  preferences (one call fewer), a video page its player settings from
  the shell's user and preferences (two fewer). An artist's songs, a
  SyncPlay room's groups, guest links and target load in parallel.
- A library page no longer asks `/Items/Filters` (a pass over the whole
  library): the filter dialog fetches its values when it first opens.
- Live search asks for 24 names and 120 items per kind while typing
  (100 and 800 on submit), and a new keystroke aborts the last one.
- The player's poster takes the hero backdrop's middle width, so the
  item page downloads one picture, not two.
- ASS fonts: only the tables naming the font (a few hundred bytes) are
  copied into WASM, and the faces share one buffer.

## Fifth audit follow-ups (2026-12-25)

Not measured unless said:
- An HLS playback's requests (playlists, then a segment every few
  seconds) reuse the item and source the last one of the same user,
  item and source loaded within 10 s (`HlsSources`), instead of loading
  the item, its media rows and versions each time
  (`hls_routes::later_requests_reuse_the_loaded_source` counts fewer
  statements: 2 instead of 14). It is emptied at once by any change
  that could take access away or change a source: an item added,
  changed or removed, a user's policy changed or the user deleted, a
  library's folders or options changed; a load under way during such a
  change is not kept. The token, the user's state and permissions are
  checked on every request regardless
  (`hls_routes::losing_access_ends_the_next_request`).
- A native remux or GPU job probes its file without the peak bitrate
  and, for Matroska, the keyframes (`probe_file_streams`): a Matroska
  file without usable Cues no longer has every cluster read at each
  playback start.
- A progressive video transcode waits at most Jellyfin's 1 s after its
  output appears, and stops waiting once the output holds 256 KiB: the
  wait is only there so an ffmpeg failing at once fails the request.
- Case-insensitive route matching (`RoutePaths`) compares a request with
  the templates of its segment count and first segment, not all ~500.
- A season's episodes (`/Shows/{id}/Episodes?seasonId=`) are chosen
  from the series' episodes read without lists; only the chosen ones
  are loaded with the lists asked for (`Fields=People` read every
  episode's credits for one season).
- Left as is: a request names its user twice (the token's permissions,
  then `UserDetails` for the route): one primary-key query against a
  list route's ~20, and carrying the details would touch every route.
  `/Shows/{id}/Episodes` without a season reads the series' columns to
  answer Jellyfin's "Series not found".

## Segment-parallel HLS encoding (ADR 0024, 2026-12-06)

Source: 10 minutes of `testsrc2` at 1920x1080, 23.976 fps (x264
ultrafast, CRF 18) with 5.1 AC-3. Output as our HLS command lines make
it: libx264 veryfast, CRF 23 capped at 8 Mb/s, 6 s MPEG-TS segments,
stereo AAC. `scripts/bench-segment-parallel.py`; host: the 2-core dev
container (Xeon 2.3 GHz).

| Workers | First segment | Segment 20 complete | CPU |
|---|---|---|---|
| 1 (threads auto) | 2.18 s | 23.0 s | 44.9 s |
| 2 (segments 0–9 and 10–20, 1 thread each) | 4.23 s | 23.95 s | 45.3 s |

On two cores the workers only divide the same CPU: no gain in
throughput and twice the time to the first segment. The mode can pay
only where one x264 cannot use the cores (many cores, small outputs) or
with slow encoders (x265, SVT-AV1). It has to be measured on such a host
before it is built or switched on (P12.3a6, moved after P12.4).

## x264 presets on this host (ADR 0025, 2026-12-06)

`scripts/bench-encoder-presets.py`: libx264 with Jellyfin's x264
options (`subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0`), CRF 23
capped at 4 Mb/s, video only, on 20 s of grainy `testsrc2` (noise 20);
speeds as ffmpeg's `speed=` reports them. Host: the 2-core dev container
(Xeon 2.3 GHz), one encode at a time.

| Output | ultrafast | superfast | veryfast | faster | fast | medium | slow |
|---|---|---|---|---|---|---|---|
| 1280x720 | 5.24× | 3.9× | 3.76× | 3.18× | 3.2× | 3.07× | 2.73× |
| 1920x1080 | 2.48× | 1.87× | 1.94× | 1.73× | 1.73× | 1.68× | 1.67× |

PSNR, veryfast against medium: 32.45 → 32.98 dB at 720p, 32.47 → 32.74 dB
at 1080p. An earlier run on a clean `testsrc2` (8 Mb/s cap) gave 8.3×
(veryfast) and 6.9× (medium) at 720p, 5.1× and 4.1× at 1080p.

Jellyfin's x264 options fix the expensive parts of the preset
(sub-pixel refinement, motion search, look-ahead), so presets slower
than medium cost time and gain nothing: on the 720p clip slow gave
33.78 dB against medium's 33.77, while without those options medium took
2.4× as long as with them. The adaptive ladder therefore ends at medium.

With the default 2× margin the learned choice on this host is medium for
720p (3.07×) and stays at veryfast for 1080p (1.94×, below the margin),
the check in `adaptive_presets::tests::slower_where_the_host_has_room`.

With the reference frames pinned to 1 for preset changes during playback
(P12.3a7b), on 12 s of the grainy 720p source: veryfast 32.51 dB in
3.32 s, faster 32.90 dB in 3.77 s, fast 32.87 dB in 3.82 s, medium
32.92 dB in 3.91 s, against medium unpinned 32.97 dB in 4.22 s.

## GPU encode quality levels (2026-12-23)

`scripts/bench-gpu-quality-levels.py` with the ignored test
`quality_levels::encode_at_every_level` (foxden-gpu): Vulkan Video's
encode quality levels (`EncodeSettings::quality_level`, 0 the driver's
default) on the development machine's integrated GPU (RADV, Mesa 26.3,
four levels for each codec), rate controlled as GPU HLS playbacks are
(VBR, average and peak at the bit rate, one keyframe in the clip).
Sources: six seconds of Xiph's derf sequences crowd_run, park_joy and
old_town_cross (1080p50) and the Sintel trailer (1080p24, frames
480-623), made into H.264 references at QP 4 at 1080p and 720p; scores
against the reference: Y PSNR, Y SSIM and VMAF 0.6.1. x264 (CRF 23
capped at the bit rate, Jellyfin's x264 options) gives the scale of a
software preset step. Speeds are pictures per second inside the encoder,
noisy (the GPU was shared): read them as rough ratios.

Mean change over level 0 (12 clip and rate pairs; AV1 4):

| | PSNR Y | SSIM Y | VMAF | Encoder speed |
|---|---|---|---|---|
| H.264 level 1 | +0.10 dB | +0.003 | +0.7 | about the same |
| H.264 level 2 (3 is the same) | +0.18 dB | +0.005 | +1.0 | -30 % |
| HEVC level 1 (the same as 0) | 0 | 0 | 0 | the same |
| HEVC level 2 | +0.01 dB | +0.001 | +0.2 | -10 % |
| HEVC level 3 | -0.04 dB | -0.001 | -0.1 | -11 % |
| AV1 level 1 (the same as 0), 720p | 0 | 0 | 0 | the same |
| AV1 level 2, 720p | +0.19 dB | +0.004 | +0.5 | -48 % |
| AV1 level 3, 720p | +0.21 dB | +0.005 | +0.8 | -67 % |
| x264 veryfast to medium | +0.28 dB | +0.006 | +2.2 | (ADR 0025) |

- H.264 gains most on hard sources at tight rates (crowd_run at 720p
  3 Mb/s: +0.40 dB, +2.6 VMAF), least on the animated trailer (+0.1 dB,
  +0.3 VMAF). Even the slowest level makes 1080p at 280 or more
  pictures a second, five times a 50 fps source.
- HEVC's levels do not buy quality on this driver; they change its rate
  control: at level 0 HEVC overshot the cap on the static
  old_town_cross by 18-22 % (4871 kbit/s for 4000, 9418 for 8000),
  levels 2 and 3 kept nearer it.
- AV1 encodes only 720p here: 1920x1080 is not whole 64x16 blocks and
  is declined (ADR 0056).
- The codec matters far more than the level. At 720p 3 Mb/s, VMAF on
  crowd_run, park_joy, old_town_cross and Sintel: H.264 level 0 44.2,
  44.1, 86.7, 96.8; HEVC level 0 53.4, 51.6, 90.0, 98.3; AV1 level 0
  56.4, 56.9, 90.2, 98.1; x264 medium 56.3, 59.0, 85.0, 94.0 (x264
  spends up to 10 % past the cap on the hard clips, less than it on
  the easy ones). On hard sources the GPU's H.264 is well below x264
  veryfast, its HEVC about level with veryfast and its AV1 near medium;
  on the easy ones all three GPU codecs score above x264 (which spends
  fewer bits there).
- crowd_run and park_joy are torture tests: every encoder scores low on
  them at these rates.
- Playback uses level 2 for H.264 and AV1 while alone on the GPU, level
  0 otherwise (ADR 0079).

## Series pages gather their episodes' crew (P15.8b, 2026-12-08)

A series page lists the directors and writers of its episodes, read from
`/Shows/{id}/Episodes?Fields=People&EnableImages=false&EnableUserData=false`
in process. Release build, demo server: a 500-episode series with 12
credits per episode answers that list in 26 ms (800 KB of JSON, decoded
in process), and its whole page in 70-90 ms against 35-40 ms for a
7-episode series. No dedicated `/foxden/` route is needed; revisit if very
long series (several thousand episodes) show up. Again in the 2026-12-25
audit (`tv_shows_routes::timing_of_a_long_series_credits`, release build,
laptop): 1,000 episodes of 15 credits answer in 47 ms (74 ms on the first
request), 1.8 MB of JSON. Still left as is.
