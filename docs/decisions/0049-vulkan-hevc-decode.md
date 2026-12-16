# 0049. Vulkan HEVC decode

## Context

P16.6b decodes the pictures `HevcStream` hands out (ADR 0048) on the
GPU, for Main and Main 10 streams, as `H264Decoder` does for H.264
(ADR 0043). Most of a decoder does not depend on the codec: the video
session, DPB and output images, the bitstream buffer, recording,
submitting and reading pictures back.

## Decision

- `DecodeSession` (foxden-gpu `vulkan::decode_session`) holds what both
  decoders share; `H264Decoder` and `HevcDecoder` keep only their
  parameter sets, parameters object and per-picture std structures.
- `HevcDecoder` picks the session profile from the bit depth: Main and
  NV12 for 8-bit pictures, Main 10 and P010
  (`G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16`) for 10-bit ones, for
  streams of the Main, Main 10 and Main Still Picture profiles (or
  compatible with one). Other profiles are declined.
- `read_output` returns a `DecodedFrame`: `Nv12Frame` or `P010Frame`
  (samples in the high 10 bits); `to_planar` gives ffmpeg's `yuv420p` or
  `yuv420p10le` for comparison with its framemd5.
- Parameter sets go to Vulkan as cros-codecs parsed them, with these
  choices:
  - The SPS's short-term sets are always described explicitly
    (`inter_ref_pic_set_prediction_flag` 0): the parser has already
    resolved predicted sets into deltas, which describe the same set.
  - Scaling lists are passed in coded order, the 32x32 lists from
    `matrixId` 0 and 3, DC coefficients as values. When scaling lists
    are on and the SPS sends none, the default lists (Table 7-6) are
    passed; a PPS without lists passes none (the SPS's apply).
  - A stream without a VPS gets one made from its SPS.
  - The VUI is not passed (decoding does not need it).
- Every picture is decoded with all references the stream state still
  keeps and its own slot set up (`IsReference` 1); the three current sets
  name DPB slots (0xFF for unused entries); the slice's RPS bit count and
  the size of the set it predicts from come from the first slice header.

## Consequences

Every HEVC fixture (B-pyramid, open GOP, Main 10, three slices with a
cropped size, default scaling lists, a stream cut at a CRA picture)
decodes bit-exact against jellyfin-ffmpeg on RADV. Explicit scaling
lists, long-term references and tiles have no fixture (x265 makes none
of them easily); they follow the same mapping. P10 output goes to the
libplacebo stage in P16.6c.
