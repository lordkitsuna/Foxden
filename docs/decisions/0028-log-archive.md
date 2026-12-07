# 0028. Old logs are archived, not deleted

## Context

Jellyfin deletes log files older than `LogFileRetentionDays` (3 by
default), and the logger prunes its own daily files to the same count.
Older logs are often the ones needed when tracking down a problem that
started weeks ago. Logs are repetitive text and compress very well. The
user asked for journald-like behaviour: keep everything, compressed in
one zstd archive, accepting slower reads of old logs.

## Decision

An extension under ADR 0005, on by default (`LogArchive` in
`extensions.toml`). The log cleanup task compresses each log past the
retention days (at least one day, never the file being written) into
`<log>/archive.log.zst` and then deletes it; the logger no longer prunes.
Each log is its own entry: a zstd skippable frame with a JSON header
(name, dates, sizes), then one zstd frame (level 19). The archive is a
plain zstd stream (`zstdcat`/`zstdgrep` read every log in order), an
entry is appended without rewriting the others, a write stopped halfway
is cut off on the next run, and one log decompresses without the rest.
`/System/Logs` lists archived logs under their own names and dates and
`/System/Logs/Log` serves them decompressed, so clients see the same
shapes. `LogArchiveMaxMegabytes` (0, no limit, by default) drops the
oldest entries when the archive grows past it.

A single solid zstd stream would compress somewhat better, but every
append would recompress years of logs and every read would decompress
them. Per-day frames already give 15–30× on log text.

## Consequences

Years of logs take tens of megabytes. Reading an archived log costs one
frame's decompression. Switched off, the server deletes old logs as
Jellyfin does; an existing archive is still listed and served.
