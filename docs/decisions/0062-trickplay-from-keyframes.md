# 0062. Trickplay thumbnails from keyframes

## Context

Jellyfin makes trickplay sheets by running ffmpeg once per width over
the whole file: every picture is decoded, the `fps` filter keeps one per
interval, each is written as a JPEG, and the JPEGs are decoded again to
be tiled. On a 3-minute 1080p H.264 clip with one width that costs
2.99 s and 32.9 s of CPU time; a film costs minutes of all cores per
width. Only what clients see must match Jellyfin (sheet layout, number
of thumbnails, playlists, DTOs; ADR 0060's spirit: same API, our own
internals). A thumbnail stands for a whole interval in the seek bar.

## Decision

Thumbnail `i` may be any picture shown in its interval
`[i * interval, (i + 1) * interval)` (foxden-media `sample_point`). The
interval's first keyframe is decoded alone; an interval without a
keyframe decodes from the keyframe before it up to the interval's start
(the picture Jellyfin's ffmpeg would pick). Thumbnails number as many as
ffmpeg's `fps` filter keeps (the duration over the interval, rounded).

Decoding is GPU first (`GpuFrameSampler`: native demuxing, Vulkan video
decoding, libplacebo scaling and tone mapping, every width from one
decode, read back as RGB) and ffmpeg otherwise (`FfmpegFrameSampler`:
one `-skip_frame nokey` run with every width stacked into one raw frame,
then one accurate seek per interval without a keyframe). Sheets are
filled in memory and encoded once (foxden-images `TileSheet`).

## Consequences

On the same clip: 0.55 s and 0.18 s of CPU time on the GPU, 1.1 s and
1.2 s with ffmpeg, against Jellyfin's 2.99 s and 32.9 s; extra widths
cost little. A thumbnail can show a picture up to one interval later
than Jellyfin's would. Files with keyframes further apart than the
interval cost one short decode per interval without a keyframe.
