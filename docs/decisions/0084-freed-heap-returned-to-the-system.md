# 0084. Freed heap memory returned to the system

## Context

After the scan of a large library the server idled at 569 to 640 MiB,
against 66 MiB at start (Phase 25; the comparison with Jellyfin,
2026-12-29). Most of it is memory glibc's malloc keeps free in the
freeing threads' arenas, returning pages unasked only from the top of a
heap. jemalloc returned it but is a new C dependency with a higher
peak; `MALLOC_ARENA_MAX=2` saved less. glibc's `malloc_trim` returns
the free pages of every arena. Its binding, like `mallinfo2`'s, is
`libc`'s and `unsafe`. The user chose this (2026-12-29).

## Decision

- `foxden-os/src/heap_trim.rs` allows `unsafe_code` for `mallinfo2()`
  (the free bytes) and `malloc_trim(0)`, on glibc only. Neither takes a
  pointer; both run under malloc's locks, from any thread.
- The `heap-trim` task samples the free bytes every 15 s and trims, on a
  blocking thread, once they rose 64 MiB above their lowest since the
  last trim (memory used and freed again, so resident).
- Without glibc the task ends at once.

## Consequence

Idle memory after heavy work falls back towards the live data, with
the same allocator. Trimmed pages fault in again when reused.
