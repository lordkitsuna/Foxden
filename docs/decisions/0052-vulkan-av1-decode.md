# 0052. Vulkan AV1 decode

## Context

P16.8b decodes the frames `Av1Stream` (ADR 0051) hands out with
`VK_KHR_video_decode_av1`, as the H.264 and HEVC decoders do (ADR 0044,
0049). Vulkan takes the sequence header in a session parameters object
and each frame's header as std structures the application fills from
its own parse; a few of their value forms are not spelled out in the
headers, and neither Mesa's nor FFmpeg's sources were at hand.

## Decision

- `foxden_gpu::Av1Decoder` over the shared `DecodeSession`: Main profile,
  NV12 for 8 bits and P010 for 10, a session the size of the
  sequence's maximum frame, one parameters object per sequence header
  (an AV1 parameters object holds exactly one).
- Film grain is not applied by the decoder: the profile asks for no film
  grain support and `apply_grain` is cleared, so the output is the
  reconstructed frame (what the DPB holds, and what libdav1d gives with
  film grain exported instead of applied). Jellyfin's ffmpeg applies the
  grain; the GPU transcodes will hand the parameters to libplacebo,
  which synthesises AV1 film grain while rendering (P16.8d).
- Value forms, each checked bit-exact on a fixture: CDEF secondary
  strengths as coded (0 to 3; the specification's 4 is given as 3),
  `LoopRestorationSize` as log2 of the unit size less 5, the loop
  filter's `update_ref_delta`/`update_mode_delta` all set when
  `loop_filter_delta_update` is (cros-codecs keeps the deltas in effect,
  not which were sent), `RefFrameSignBias` with bit 1 for `LAST_FRAME`,
  `frameHeaderOffset` at the frame header OBU's (or frame OBU's) first
  byte, tile offsets past each tile's size field.
- Declined with `GpuError::NotSupported`: frame id numbers
  (`expectedFrameId` is not followed), superres, frames of another size
  than the sequence's maximum (reference scaling). Each is rare in
  stored media; such streams stay with ffmpeg.

## Consequences

Every AV1 fixture (hierarchical GOPs with hidden frames, 10 bits, tiles,
key and intra-only frames, overlays, film grain parameters, loop
restoration) decodes bit-exact against libdav1d. The declined features
need fixtures before they can be taken.
