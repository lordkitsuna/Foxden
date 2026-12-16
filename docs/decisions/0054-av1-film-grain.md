# 0054. AV1 film grain added by the libplacebo stage

## Context

The Vulkan AV1 decoder gives the reconstruction without film grain (ADR
0052): the drivers do not apply it, and the grain belongs to the picture
as shown, not to the references. Jellyfin's ffmpeg adds it in software
(libdav1d), so a transcode without it looks cleaner than the source and
than Jellyfin's output.

## Decision

- `foxden_gpu::FilmGrain`: a frame's grain parameters with the coded offsets
  removed, built from cros-codecs' `film_grain_params` (which already
  loads them for `update_grain` 0 and for frames shown again).
- `av1::StreamEvent::Output` carries the grain of the frame as shown
  (the header of a `show_existing_frame` for a frame shown again), and
  foxden-media's `SourceEvent::Output` passes it on.
- `PlaceboStage::render` takes `Option<&FilmGrain>` and sets it as the
  source frame's `pl_frame.film_grain` (`PL_FILM_GRAIN_AV1`, filled as
  libplacebo's libavutil helper fills it); libplacebo synthesises and
  adds it while rendering, on the GPU.

## Consequences

Luma grain matches libdav1d's within rounding (over 40 dB on a clip with
strong grain, 25 to 34 dB without it) and ffmpeg's libplacebo filter's
to 88 dB. Chroma grain is added too, but the stage's chroma path (up to
full size and back down through filters) smooths most of it, as it does
in ffmpeg's libplacebo filter. Parameters past the specification's
limits (more points than allowed, point values not increasing) give no
grain: libplacebo does not check them. `clip_to_restricted_range` has
no libplacebo counterpart: it clips to the range the picture's colour
description gives (limited range video always to the legal range), as
ffmpeg's libplacebo filter does. H.274 film grain (HEVC, H.264 SEI) is not
read.
