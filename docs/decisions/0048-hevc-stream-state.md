# 0048. HEVC stream state over cros-codecs' parser

## Context

Like H.264 (ADR 0043), Vulkan Video decodes HEVC slice segments and
leaves the rest to the application: parameter sets, picture order
counts, reference picture sets, the decoded picture buffer and output
order (PLAN P16.6). cros-codecs 0.0.6 has an HEVC parser, a DPB with the
C.5.2 bumping rules and the picture order count process; its stateless
decoder (behind the `backend` feature) shows how they fit.

## Decision

- `foxden_gpu::hevc::HevcStream` drives cros-codecs' `h265` parser, `Dpb`
  and `PictureData` and yields `StreamEvent`s, as `H264Stream` does:
  `Decode` with a picture's slice segments (three-byte start codes,
  dependent segments too), `PicOrderCntVal`, IRAP/IDR flags, every
  reference still marked (slot, order count, long-term flag) and the
  three sets the picture predicts from (`RefPicSetStCurrBefore`,
  `RefPicSetStCurrAfter`, `RefPicSetLtCurr`) as DPB slots; `Output` with
  the slot to read. Reference lists are not built: Vulkan's driver
  builds them from the slice headers.
- The reference picture set (8.3.2) is our own port
  (`reference_picture_set`): a reference a picture predicts from that is
  missing is an error (cros-codecs only warns); long-term pictures are
  found and marked before short-term ones are looked up.
- The RASL pictures of the IRAP picture decoding starts at (the first,
  or one after an end of sequence) are neither decoded nor output
  (8.1.3): a segment starting at a CRA picture decodes without the
  pictures before it.
- The DPB holds `sps_max_dec_pic_buffering_minus1 + 1` pictures of the
  highest sub-layer (the stream's own need, not the level's maximum);
  slots are that plus one.
- Declined with `DecodeError::Unsupported`: chroma other than 4:2:0,
  bit depths other than 8 or 10 (or luma and chroma differing). Layers
  above the base layer are ignored.
- `DpbSlot` and `PictureId` are shared by both codecs (`foxden_gpu::h264`
  and `foxden_gpu::hevc` re-export them).

## Consequences

The Vulkan HEVC decoder (P16.6b) follows these events as the H.264
decoder does. Streams relying on generated unavailable references
(8.3.3, a CRA treated as BLA by external means) are not handled; such
streams fail and fall back to ffmpeg.
