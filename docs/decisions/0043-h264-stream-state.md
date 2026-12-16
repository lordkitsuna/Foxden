# 0043. H.264 stream state over cros-codecs' parser

## Context

Vulkan Video decodes slices; everything else of the H.264 decoding
process is the application's: parsing parameter sets and slice headers,
picture order counts, reference marking, the decoded picture buffer and
the output order (PLAN P16.3). Writing a parser is long and error prone;
the crates that have one either bind a C library or decode on the CPU.

## Decision

- foxden-gpu depends on `cros-codecs` 0.0.6 (ChromeOS, BSD-3-Clause) with
  default features off, which builds only its `codec` module: parsers
  and DPB building blocks for H.264, HEVC, VP9 and AV1, no backend.
- foxden-gpu's own `H264Stream` drives them (cros-codecs' stateless decoder,
  behind its `backend` feature, served as the reference). It yields
  `StreamEvent`s: `Decode` with a picture's slices (three-byte start
  codes), order counts, references and their DPB slots, and `Output`
  with the slot to read. A consumer handles the events in order; a slot
  named by `Output` stays untouched until the next `Decode`.
- Picture order counts are our own (`PictureOrder`): cros-codecs' type 1
  sums the whole offset cycle instead of 8-9's prefix.
- Declined with `DecodeError::Unsupported` (the job falls through to the
  next backend): interlaced coding, data partitioning, slice groups,
  frame_num gaps, chroma other than 4:2:0, bit depths above 8.
- Slots: the DPB's size plus one for the picture being decoded.

## Consequences

HEVC and AV1 (later phases) reuse the same crate. Its API is young
(0.0.x): upgrades are deliberate. The stream state is tested on the CPU
against jellyfin-ffmpeg's output order for each fixture in
`testdata/video` (`scripts/gen-video-fixtures.sh`).
