# 0051. AV1 stream state over cros-codecs' parser

## Context

Vulkan Video decodes an AV1 frame from its frame header and tiles and
leaves the rest to the application: the sequence header, the eight
reference frame slots (`RefFrame`), which frames are output and when
(PLAN P16.8). cros-codecs 0.0.6 has an AV1 parser (sequence and frame
headers, tile groups, the reference frame update process); its
stateless decoder (behind the `backend` feature) shows how it is driven.
Read in its source: the parser panics on a set `obu_reserved_1bit`, an
OBU without a size field in the low overhead format, an `obu_size` past
the data's end, a tile group before any frame header, and frame headers
with `buffer_removal_time` (its vector is never sized).

## Decision

- `foxden_gpu::av1::Av1Stream` takes OBUs in the low overhead format (what
  MP4, Matroska and WebM carry), a sample or a whole stream per `push`,
  and yields `StreamEvent`s as the H.264 and HEVC stream states do:
  `Decode` with a frame's header OBU (or frame OBU) and tile group OBUs,
  each tile's offset and size in them, the DPB slot of each reference
  frame name and the references' saved state (`Av1Reference`: frame
  type, order hints, sign bias, CDF and segmentation flags); `Output`
  with the slot to read.
- Output order is decode order: each temporal unit shows one frame,
  either a frame with `show_frame` or an earlier hidden one by
  `show_existing_frame` (a key frame shown so refreshes every slot,
  7.21). Nothing is reordered.
- DPB slots are nine: the eight reference slots and the frame being
  decoded; a frame takes the lowest slot no reference holds.
- Each OBU's framing is read first (`ObuFraming`): bad framing is an
  error, not a panic, and an OBU without a size field (allowed for the
  last OBU of an ISOBMFF sample) gets one written in. A tile group with
  no frame header before it is an error.
- A temporal delimiter fed to the parser first settles it on the low
  overhead format (it otherwise probes the first data for Annex B).
- Frames before the first key frame are dropped (a segment starts at
  one).
- Declined with `DecodeError::Unsupported`: profiles other than Main,
  monochrome, 12 bits, sequences with decoder model parameters (the
  parser would panic), large scale tile (tile list OBUs). Operating
  point 0 only, as the parser chooses.
- cros-codecs keeps `RefFrameSignBias` from `LAST_FRAME` at index 0;
  `Av1Reference::sign_bias` puts it in Vulkan's bit order (bit 1 for
  `LAST_FRAME`).

## Consequences

The Vulkan AV1 decoder (P16.8b) follows these events. Known gaps of the
parser that the fixtures do not reach: a key frame shown by
`show_existing_frame` leaves the slots' order hints at 0, and the global
motion parameters without a primary reference frame leave `ALTREF_FRAME`
unset; streams that rely on either may decode wrongly. Film grain is
parsed but not yet applied (P16.8b decides where).
