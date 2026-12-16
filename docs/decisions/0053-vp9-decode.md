# 0053. VP9 decode: our own header parser, Vulkan VP9, driver faults

## Context

P16.8c adds VP9 (profiles 0 and 2) to the GPU decoders. The plan named
cros-codecs' VP9 parser, as for H.264, HEVC and AV1. Read and run, its
0.0.6 parser panics on an empty packet, on a short packet whose last
byte looks like a superframe marker and on superframe sizes past the
packet, and it reads segmentation feature values wrongly (sign
extension: a quantizer delta of +200 comes out as -56, a reference
frame of 3 as -1; the skip feature underflows in debug builds). VP9's
uncompressed header is small, and Vulkan needs nothing from the
compressed header (the hardware parses it).

## Decision

- `foxden_gpu::vp9`: our own uncompressed header parser (`HeaderParser`,
  6.2 and 7.2 of the VP9 specification: colour config, frame sizes from
  references, loop filter deltas and segmentation features carried over
  frames, `setup_past_independence`, tile columns) and superframe split
  (Annex B); `FrameHeader` is public, as the cros-codecs headers are for
  the other codecs.
- `Vp9Stream` takes packets (a frame or a superframe; WebM, MP4 and IVF
  samples) and yields `Decode`/`Output` events as the other stream
  states do. Every packet shows one frame (a hidden alt-ref frame is
  shown later by a one-byte `show_existing_frame` packet), so output
  order is packet order. Nine DPB slots; a new frame avoids the last
  decoded frame's slot while another is free. Decoding starts at a key
  frame. Profiles 1 and 3 and 12 bits are declined.
- `UsePrevFrameMvs` is the stream's: the last decoded frame (frames
  shown again do not count) has the same size, was shown and was not
  intra-only, and the frame is an inter frame and not error resilient
  (libvpx's rule; every fixture decodes bit-exact with it).
- `foxden_gpu::Vp9Decoder`: no parameters object (VP9 has none), the frame's
  own bytes uploaded (offsets of the compressed header and tiles from
  the header sizes), the session sized from the frame; a frame of
  another size than the decoder's needs a new decoder (a key frame
  does; reference scaling is declined). The device enables the
  `videoDecodeVP9` feature with the extension. Loop filter deltas are
  given in effect, with every update bit set on frames that send deltas,
  as for AV1 (ADR 0052).
- Known driver faults (`vulkan::driver_quirks`): a profile a driver
  offers but decodes wrong is left out of the capabilities and declined
  by the decoder. RADV (Mesa 26.3) decodes every inter frame of 10-bit
  VP9 wrong, through ffmpeg's Vulkan decoder as well (about 5 dB PSNR);
  our output equals ffmpeg's frame for frame, so the mapping is not at
  fault. VP9 profile 2 therefore stays with ffmpeg on RADV.

## Consequences

Every 8-bit VP9 fixture (alt-ref layers with superframes and frames
shown again, backward adaptation, an odd size, two tile columns, error
resilient frames, segmentation with temporal maps, cyclic refresh, a
key frame with a new size) decodes bit-exact against ffmpeg. Profile 2
is checked bit-exact on drivers without the fault; on RADV its test is
skipped. Intra-only frames, tile rows and most segmentation features
are parsed but no fixture reaches them (libvpx through ffmpeg does not
produce them). The fault entry should be dropped once a Mesa release
decodes `vp9_profile2` right (see docs/pitfalls.md).
