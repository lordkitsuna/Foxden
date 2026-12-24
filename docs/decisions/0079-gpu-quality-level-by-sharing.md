# 0079. GPU playbacks alone encode at a better quality level

## Context

Vulkan Video offers encode quality levels, whose meaning is the
driver's. Measured on the development machine's integrated GPU (RADV,
four levels; `docs/performance.md`, "GPU encode quality levels"):
H.264 at level 2 (the same as 3) gains about 0.18 dB PSNR, 0.005 SSIM
and 1 VMAF point over level 0 for 30 % of the encoder's speed, AV1 about
0.2 dB for half of it, and HEVC's levels change only its rate control.
Even the slowest level encodes 1080p at several times real time, so a
playback with the GPU to itself has the time to spare; with others
playing, the encoder's time is theirs too. The software path makes the
same trade with x264 presets (ADR 0025).

## Decision

- A segment's encoder takes level 2 for H.264 and AV1 while its playback
  is alone on the GPU (`GpuPlaybacks`, ADR 0078: no other GPU playback
  asked for a segment in the last 30 seconds), level 0 otherwise; HEVC
  always takes level 0 (`gpu_encode_settings::quality_level`), and no
  level past the device's.
- The level is chosen per segment (`GpuTranscode::set_alone`, called by
  `GpuSegmentLanes` before each): every segment opens its own encoder
  and starts with a keyframe. Segments made ahead are made alone.
- MP4 samples carry no parameter sets: every segment depends on the
  init segment's, written by the first encoder at level 0. A segment
  encoder at another level that writes other parameter sets is dropped
  for one at level 0, and the playback stays there, with a warning
  (RADV writes the same at every level: `quality_levels::
  parameter_sets_do_not_depend_on_the_level`).

## Consequences

A lone GPU playback gets slightly better pictures at the same bit rate
on H.264 and AV1, and its encoder runs 30-50 % slower, still far ahead
of real time; nothing changes while several share the GPU. A playback's
segments may differ in level as others start and stop. Levels were
measured on RADV only: on other drivers level 2 means whatever they
make it.

## Notes

- 2026-12-23: only segments made ahead take level 2. A segment a
  request waits for (a start, a seek: neither made nor being made) is
  made at level 0: at level 2 each frame's stages wait on each other
  longer, so such a segment comes about 10 % later, while nobody waits
  for one made ahead. A playback with one lane (picture subtitles burnt
  in, or a lane that failed) therefore stays at level 0.
- 2026-12-23: an encoder that cannot be made at level 2 (an error, not
  only other parameter sets) also holds the playback back at level 0,
  instead of failing the segment. The hold-back is shared by the
  playback's lanes, so it is found out and logged once.
