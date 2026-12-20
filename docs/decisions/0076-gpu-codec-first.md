# 0076. The transcode codec the GPU encodes comes first

## Context

A client lists the video codecs it takes for a transcode, in its order of
preference (jellyfin-web: AV1, HEVC, H.264, VP9; the viewer can put one
first). Jellyfin encodes to the first the administrator allows
(`AllowHevcEncoding`, `AllowAv1Encoding`). Foxden's backends are asked
only after that choice, so a GPU that encodes H.264 but not AV1 (Mesa
26.3.1's ANV, docs/pitfalls.md) left a browser's AV1 transcode to ffmpeg
in software, slow for 4K, while the GPU could have made H.264.

## Decision

- The user decided on 2026-12-19: the codec is the client's first that
  the GPU pipeline takes for this playback; when the GPU takes none, the
  client's first the server may encode, as before. So the order is the
  client's preference among the GPU's codecs, then the client's
  preference among the rest.
- `BackendChain::prefer_gpu` does it for HLS video transcodes: when the
  backends do not pick the GPU for the job as Jellyfin would build it,
  it builds it again with each later allowed codec first and keeps the
  first the GPU takes. Copies, audio and progressive transcodes are left
  as they are (the GPU makes HLS only).
- `HlsCall::job` builds every HLS request's job that way, so the master
  playlist, the media playlist and the segments agree on the codec.

## Consequences

A client may get H.264 where Jellyfin would send AV1 or HEVC, at the
quality the bit rate allows; the GPU keeps up with 4K where software
encoders often do not. A GPU that fails a playback partway does not
change the codec: the choice is made from what it offers at start-up.
