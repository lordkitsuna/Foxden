# 0046. Vulkan H.264 encode

## Context

P16.5a encodes the pictures the libplacebo stage (ADR 0045) renders,
with Vulkan Video, for the GPU transcode path (P16.5b). Players need a
plain, widely decodable stream; HLS segments start at keyframes.

## Decision

- `H264Encoder` writes High profile, progressive 4:2:0 8-bit: an IDR
  picture every `keyframe_interval` pictures (or when asked), P pictures
  with one reference in between, no B pictures (RADV prefers none, and
  output order then equals decode order: picture order count type 2,
  `max_num_reorder_frames` 0 in the VUI). CABAC and the deblocking
  filter are on; the 8x8 transform is off (RADV does not honour it).
- The SPS is cropped from whole macroblocks to the picture size and
  carries the VUI: colour (`VideoColour`), square pixels, timing from
  the frame rate. The level is the lowest of table A-1 that fits size,
  macroblock rate and peak bitrate (`H264EncodeSettings::level_idc`).
  The SPS and PPS bytes come from the driver
  (`vkGetEncodedVideoSessionParametersKHR`) and are repeated before every
  IDR picture.
- Rate control: CBR, VBR (average and maximum) or a constant quantiser
  (rate control disabled), set at the session reset and repeated with
  every later begin.
- The DPB is one NV12 image with two array layers: RADV's encoder does
  not offer separate reference images. Input pictures are `ScaledFrame`s
  made for the encoder (`PlaceboStage::new_encoder_frame`): the coded
  size, also usable as encode source, shared between the general and
  encode families; libplacebo renders into the top left picture area.
- Each encode records, submits and waits, then reads the feedback query
  (offset, bytes written, status) and copies the bytes out of a mapped
  buffer. Synchronous, like decode and the stage.

## Consequences

The fixture, scaled to 192x136 (cropped from 192x144), encodes and
decodes again above 35 dB at QP 20, with IDR pictures where asked;
jellyfin-ffmpeg decodes the stream without complaint. One second at
400 kbit/s lands near the target for CBR and VBR (430 kbit for CBR).
Coded sizes below the driver's minimum (128x128 on RADV) are declined.
Pipelining and B pictures are left for later; more references only if
quality calls for them.
