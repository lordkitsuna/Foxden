# 0075. A patched cros-codecs in vendor/

## Context

foxden-gpu parses H.264, HEVC and AV1 headers with cros-codecs 0.0.6
(ADR 0043, 0048, 0051). Its HEVC slice header parser keeps
`entry_point_offset_minus1` in a `[u32; 32]` but reads as many offsets
as the picture's geometry allows, so a slice header with more than 32
entry points indexes out of bounds and panics. Wavefront parallel
processing (WPP) writes one entry point per CTU row after the first,
and x265 turns it on by default: a 2160-line picture with 64-pixel CTUs
has 34 rows, 33 entry points. So every 4K x265 encode with one slice per
picture panicked on the GPU path. A tester met it: the HLS segment
request panicked while it held its playback's lock, the poisoned lock
failed the requests after it, and no segment was ever served.

0.0.6 is the latest release and upstream's main branch still has the
array (checked 2026-12-19; reported as chromeos/cros-codecs#108). Checking slice headers before cros-codecs
does, as `Av1Stream` checks OBU framing (ADR 0051), would mean parsing
the whole slice header ourselves: the entry points are near its end.
Foxden's own VP9 parser (ADR 0053) shows the cost of replacing a parser.

## Decision

- `vendor/cros-codecs` is cros-codecs 0.0.6 as published on crates.io,
  without the test data its own unit tests read (they are not built
  here) or the ChromeOS build and CI files. `[patch.crates-io]` in the
  workspace manifest points the dependency at it; `exclude` keeps it out
  of the workspace's lints and tests.
- The one change: the HEVC slice header parser keeps the first 32 entry
  point offsets and reads past the rest; offsets of 17 to 32 bits are
  read in two parts, as `read_bits` takes at most 31. Neither foxden-gpu
  nor Vulkan Video uses the offsets.
- While the copy is here it also carries the guard upstream asked a
  patch for in chromeos/cros-codecs#100: a slice header with more than
  16 long-term pictures (the arrays' size; conforming streams need no
  more) is a parse error rather than a panic. Only a broken or hostile
  stream reaches it, so no fixture covers it.
- Since the 2026-12-22 audit the crop arithmetic saturates too: crop
  offsets come from the stream unchecked.
- Since a 2026-12-29 report on damaged HEVC and AV1 streams, short NAL
  units, out of range sub-layer counts and scaling list deltas, tile
  sizes past their tile group and short frame OBUs are parse errors
  rather than panics, and the HEVC parameter set extensions are read in
  the specification's order (FOXDEN.md has the list).
- `vendor/cros-codecs/FOXDEN.md` lists the changes.
- `hevc_wavefronts` (scripts/gen-video-fixtures.sh: 16-pixel CTUs, 36
  rows, 35 entry points) is parsed and decoded bit exact in foxden-gpu's
  tests.
- Separately, a panic while a segment is made now drops the playback, as
  a failed segment does, so the next request opens it again instead of
  failing on the poisoned lock.

## Consequences

Updating cros-codecs means comparing a new release against FOXDEN.md:
drop the copy and the patch once upstream fixes both, else carry the
changes forward. Foxden's licence check
covers the copy through its own manifest (BSD-3-Clause).
