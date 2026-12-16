# 0056. Vulkan AV1 encode

## Context

P16.9c adds AV1 output to the GPU pipeline where the device encodes it
(`VK_KHR_video_encode_av1` with its `videoEncodeAV1` feature). The
encode session, rate control and session parameters are shared with
H.264 and HEVC (ADR 0055). RADV (Mesa 26.3, VCN 4) offers AV1 Main
encode with one reference (LAST only), 64x64 superblocks, q indexes
8-255, level 6.1 at most, and codes frames in whole 64x16 blocks
(`codedPictureAlignment`).

## Decision

- `foxden_gpu::Av1Encoder`: Main profile, 8-bit 4:2:0, key frames and
  inter frames with one reference (LAST), two DPB slots as H.264 and
  HEVC. A key frame refreshes all eight AV1 reference slots, an inter
  frame the slot of its DPB slot; every reference name points at the
  reference's slot, and the reference goes by the lowest name the device
  takes for single reference prediction (RADV: LAST only); order hints are 8 bits; no frame inherits
  probabilities (`primary_ref_frame` none); the device chooses tiles,
  loop filter, CDEF and restoration.
- The sequence header (`Av1SequenceHeader`) has order hints and CDEF,
  no frame ids, superres or film grain, and one operating point at the
  level `av1_level` (Annex A, Main tier) picks; the bytes every key
  frame repeats are the ones the driver writes. Each encoded frame is a
  temporal unit of the low overhead format: a temporal delimiter, the
  sequence header before a key frame, then the driver's OBUs.
- Quantisers stay on the 0-51 scale `RateControl::ConstantQuantiser`
  uses: AV1's q index is five times it, and the device's q index range
  is checked on that scale, from 1 (q index 0 would be lossless, which
  the frame headers do not code).
- Rate control is declined on a device that needs the frames left in
  each GOP with every picture (`requiresGopRemainingFrames`), for all
  three codecs; RADV does not need them. The level follows Annex A's
  picture size, sides, frame headers and luma samples per second and
  Main tier bitrate.
- Frames are coded at the picture size only when it is whole blocks of
  the device's alignment: otherwise the device codes a larger frame
  (RADV: 136 rows as 144), and AV1 has no crop window (decoders take the
  render size as a display hint at most). Such sizes are declined, and
  ffmpeg encodes them.
- The device's `videoEncodeAV1` feature is enabled when offered, and
  AV1 encode is listed in its capabilities only then; feature structures
  are queried only for extensions the device offers.

## Consequences

An AV1 stream from the GPU decodes on the GPU and with libdav1d to the
same frames, close to the input, with key frames where asked, also past
256 frames; CBR lands near its target. On RADV, 1280x720 and 3840x2160
encode on the GPU while 1920x1080 (1080 is not a multiple of 16) stays
with ffmpeg.

## AV1 output in foxden-media (P16.9c2)

A job whose output codec is `av1` takes the GPU path when the device
encodes AV1 Main at the output size and codes that size exactly.
`CodecCapability::frame_alignment` holds, for AV1 encode, the steps
`Av1Encoder` checks (the least common multiple of the coded picture
alignment and the encode input granularity, one rule in
`vulkan::frame_alignment`), and `is_aligned` lets the backend decline
other sizes before the job opens, so 1920x1080 goes to ffmpeg on RADV.
Other codecs have no alignment (they crop), so their check is unchanged.

`GpuOutputCodec::Av1` and `GpuEncoder::Av1`; fMP4 tracks use the `av01`
sample entry. Its `av1C` record (`encoded_av1::av1_config`) takes
profile, level, tier, bit depth, monochrome, subsampling and chroma
sample position from the driver's sequence header as foxden-probe parses it
(`foxden_probe::av1`, now public with its OBU splitter `av1::obus`), with
that header as configuration OBU; a header that does not parse leaves
the job without a codec record, as for H.264 and HEVC. Samples are
temporal units without temporal delimiters (AV1 in ISOBMFF 2.4); key
frames keep their sequence header, as sync samples must. AV1 does not go
into MPEG-TS segments (the packaging check declines it, as for copies).
