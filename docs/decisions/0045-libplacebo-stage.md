# 0045. The libplacebo stage

## Context

P16.4 scales decoded pictures and converts their colours on the GPU with
libplacebo (ADR 0042), on foxden-gpu's own Vulkan device, so decoded images
reach it without copies and its output can go to the encoder (P16.5).

## Decision

- `PlaceboStage` imports `VideoDevice` with `pl_vulkan_import`: the
  general queue for graphics, compute and transfer; the device's
  extensions; libplacebo's required features (Vulkan 1.2
  `timelineSemaphore` and `hostQueryReset`), which `VideoDevice` now
  enables with `synchronization2`. libplacebo uses its own link to the
  Vulkan loader (`get_proc_addr` null); it is the loader vulkanalia
  opens.
- Queues are shared: `VideoDevice` holds one lock taken for every
  submit and idle wait, ours and libplacebo's (`lock_queue` /
  `unlock_queue` callbacks).
- Decoded NV12 images are wrapped per render (`pl_vulkan_wrap`) and
  passed as a two-plane `pl_frame` (luma; Cb and Cr), chroma sited left.
  The decoder's output images (or DPB images when outputs coincide) are
  now made `SAMPLED` with `MUTABLE_FORMAT | EXTENDED_USAGE`, so
  libplacebo can make R8 and RG8 plane views; foxden-gpu's own view of them
  is limited to the video usages with `VkImageViewUsageCreateInfo`.
- (P16.6c1) Decoded P010 images are wrapped the same way, with 10 bits
  in the high bits of 16 (`pl_bit_encoding` 16/10/6). `render` takes a
  `DecodedImage` that either decoder lends (`output_image`), not a
  decoder. Rendering goes through RGB, so samples outside the
  limited range (below black, above white) are clipped.
- `ScaledFrame` is the target: an NV12 image of any even size on the
  general queue, rendered into through its plane views
  (`COLOR_ATTACHMENT`, `STORAGE`) and read back as `Nv12Frame`.
- Each `render` releases both images to libplacebo, renders with
  libplacebo's default parameters, holds both back (the source in the
  decoder's layout, the target ready to copy) on a timeline semaphore
  and waits for it on the host. Synchronous like the decoder; pipelining
  comes with the transcode path.
- Colours are `VideoColour`, the H.273 code points as newtypes (H.264 and HEVC VUI,
  AV1); unknown values are left for libplacebo to guess.

## Consequences

Same-size rendering keeps luma within one step (dithering). Chroma
goes up to full resolution and back down, so sharp colour edges blur
(about 31 dB on testsrc2, whatever the siting). Halving lands nearest a
2x2 box average and well away from a shifted one; a BT.601 matrix is
converted to BT.709. All of it is clean under the validation layer.
Tone mapping (P16.7) and overlays (P16.10) build on the same stage.
