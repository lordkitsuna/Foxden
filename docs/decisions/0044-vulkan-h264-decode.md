# 0044. Vulkan H.264 decode

## Context

P16.3b decodes the pictures `H264Stream` (ADR 0043) hands out with
Vulkan Video. Drivers differ in where decoded pictures go (their own
output image, or the DPB slot), in whether each DPB slot may be its own
image, and in their queues: a video decode queue usually has no
transfer, compute or graphics capability.

## Decision

- `VideoDevice` opens a third queue, in a family with graphics, compute
  and transfer (the "general" queue): frames are read back there now
  and handed to libplacebo there in P16.4.
- `H264Decoder` serves one sequence (coded size, DPB slot count,
  profile); `fits` says when a stream needs a new one. Profiles:
  Baseline (Constrained Baseline included), Main, High, progressive,
  8-bit 4:2:0. The session parameters object is rebuilt whenever an
  SPS or PPS arrives with new contents.
- Images: one NV12 image per DPB slot (the driver must offer separate
  reference images, else the job falls through), plus one output image
  per slot when the driver keeps DPB and output distinct; when they
  coincide, outputs are read from the DPB slot. Images read on the
  general queue are shared concurrently between the two families, so no
  ownership transfers are needed.
- Each decode and each read-back records, submits and waits on a fence.
  Simple and enough for the tests; pipelining (several pictures in
  flight, timeline semaphores between decode and the libplacebo stage)
  comes with the transcode path (P16.5).
- Scaling lists go to the driver in bitstream (zigzag) order, every list
  explicit (the parser has applied the fall-back rules).

## Consequences

Every fixture decodes bit for bit like jellyfin-ffmpeg, clean under the
validation layer. Drivers that only offer a DPB image array, and the
coincide mode, are not yet exercised on real hardware (the laptop's RADV
offers separate images and distinct outputs). Coded sizes below the
driver's minimum (64x64 on RADV) are declined.
