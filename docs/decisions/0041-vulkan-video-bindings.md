# 0041. Vulkan Video through vulkanalia, unsafe only in foxden-gpu's module

## Context

The GPU pipeline (Phase 16) talks to Vulkan Video directly. The project plan named
`ash` for the bindings, but its last release (0.38, April 2024, headers
1.3.281) predates VK_KHR_video_encode_av1, VK_KHR_video_decode_vp9 and
VK_KHR_video_maintenance2, which P16.8 and P16.9 need and which RADV
already offers. Section 3.2 denies `unsafe` except in FFI crates with an
ADR.

## Decision

- `foxden-gpu` (L1) uses `vulkanalia` 0.35 (Apache-2.0, current headers),
  loading the system's Vulkan loader at run time (`libloading`), so no
  Vulkan headers or link-time library are needed to build (user
  decision 2026-12-09).
- `unsafe` is allowed in `foxden_gpu::vulkan` only; every block carries a
  `// SAFETY:` comment. The crate's plain types (profiles, capabilities,
  errors) are always built.
- Cargo feature `vulkan` (foxden-gpu default, forwarded by foxden-server's
  default `vulkan`): without it `foxden_gpu::probe` answers `NotBuiltIn`.
- The backend chain is native remux → `GpuBackend` → ffmpeg; the GPU
  backend takes the jobs the startup probe's device can transcode
  (P16.5b2, ADR 0047) and declines the rest with the reason.

## Consequences

AV1 encode and VP9 decode need no hand-written structures. vulkanalia's
wrapper of `vkGetPhysicalDeviceQueueFamilyProperties2` takes no `pNext`
chain, so foxden-gpu calls that command through its function pointer.
