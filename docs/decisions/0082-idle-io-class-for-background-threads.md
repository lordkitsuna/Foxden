# 0082. Background threads in the idle I/O class

## Context

Background work (scans, probes, pictures, loudness, intro detection)
runs at nice 19 so playback and requests come first. On Linux the nice
value also gives a thread best-effort disk priority 7, which only BFQ
tells apart: mq-deadline, the usual scheduler for hard disks and SATA
SSDs, honours I/O classes but not levels, so a scan's reads competed
with streams as equals (2026-12-25 audit, P4#9). `none` and kyber (the
default for NVMe drives) ignore priorities, so there it changes
nothing. Not measured. The idle class fixes that,
but `ioprio_set` has no safe wrapper: rustix and the nix in use lack
it, and the `ioprio` crate (2021) pulls in an old nix. Section 3 of
`docs/architecture.md` allows `unsafe_code` only with an ADR.

## Decision

- `foxden-os/src/thread_priority.rs` alone allows `unsafe_code`, for one
  `libc::syscall(SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, idle)` on the
  calling thread (Linux only); its test reads the class back with
  `SYS_ioprio_get`. Both take integers and touch none of the caller's
  memory.
- A failure is logged and ignored, as for the nice value.

## Consequence

Background threads and the ffmpeg they start get the disk only when no
one else wants it. The unsafe surface is two calls with a `SAFETY`
comment each; it goes when rustix wraps `ioprio_set`.
