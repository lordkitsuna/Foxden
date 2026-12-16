# 0055. Vulkan HEVC encode, on an encode session shared with H.264

## Context

P16.9 adds HEVC output to the GPU pipeline. The H.264 encoder (ADR
0046) held everything in one type: the session, DPB, bitstream buffer,
feedback query, rate control, the recording of an encode, and the
checks against the device. Only the parameter sets, the picture
numbering and the per-picture structures depend on the codec; AV1
(P16.9c) will need the same split.

## Decision

- `vulkan::EncodeSession` holds what every encoder shares and records
  one picture's encode from a codec's `PictureEncodeInfo` (begin slots
  and the encode info chain). `encode_session::check_settings` checks
  size, frame rate, keyframe interval, rate control, P references and
  feedback; the codec checks its level. `EncodeLimits<C>`,
  `EncodeRateControl::new(settings, codec)` and `EncodeSessionParameters`
  (`ParameterSets::H264`/`Hevc`) take either codec.
  `H264EncodeSettings` is now `EncodeSettings`; each codec's level
  table is its own module (`h264_level`, `hevc_level`), and
  `PlaceboStage::new_encoder_frame` is now `new_h264_frame`.
- `foxden_gpu::HevcEncoder`: Main profile, Main tier, IDR and P pictures with
  one reference (as H.264: two DPB slots, no reordering), the short-term
  reference set in each slice header (one picture back), one slice
  segment, SAO and AMP on, `cu_qp_delta` for rate control. The coding
  tree block is the largest the device offers and the transform sizes
  its smallest and largest; the smallest coding block is 8x8, or larger
  than the smallest transform if that is 8x8 or more (7.4.3.2.1); the transform hierarchy depth is the most
  the specification allows, so whatever the hardware picks is legal.
- The coded size is the picture size rounded up to a common multiple of
  the device's input granularity (RADV: 64x16) and the smallest coding
  block, cropped by
  the conformance window; the level (`hevc_level`, table A.8) follows
  from the coded size, frame rate and bitrate (Main's VCL factor 1000,
  as the H.264 level uses High's VCL factor). The VPS, SPS and PPS
  every keyframe repeats are the ones the driver writes
  (`vkGetEncodedVideoSessionParametersKHR`).
- `PlaceboStage::new_hevc_frame` makes the frame the encoder takes.

## Consequences

An HEVC stream from the GPU decodes on the GPU and with ffmpeg's own
decoder to the same pictures, close to the input (over 35 dB at QP 20),
cropped to the picture size, with a keyframe where asked, also past the
256 pictures the picture order count bits hold; CBR lands near its
target. Rate control is declined on devices that need the remaining GOP
frames with every picture (`requiresGopRemainingFrames`, ADR 0056);
forced keyframes break the regular GOP the rate control is told of. HEVC needs coded sizes of at least the device's minimum
(RADV: 130x128), which the encoder checks. Main 10 is not encoded: the
pipeline renders to 8 bits.

## HEVC output in foxden-media (P16.9b)

A job whose output codec is `hevc` (or `h265`) takes the GPU path when
the device encodes HEVC Main at the output size (`gpu_backend`).
`GpuEncode.codec` names the output; `gpu_encoder::GpuEncoder` holds
either encoder. fMP4 tracks use the `hvc1` sample entry, as Jellyfin
tags HEVC, with an `hvcC` record (`encoded_hevc::hvc_config`) whose
profile, tier and level come from the SPS the driver wrote and whose
parameter set arrays are complete; samples carry no parameter sets.
MPEG-TS segments get them back from the record, as for copied HEVC.
The stream is Main 8-bit even when Main 10 is asked for, as Jellyfin's
own HEVC encodes are. The master playlist's `CODECS` still names the
level the job asks for (Jellyfin's default 4), while the encoder picks
the level the stream needs; the H.264 path has the same gap.
