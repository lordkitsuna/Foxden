# 0074. Intel's Vulkan Video behind a setting

## Context

Mesa's Intel driver (ANV) offers Vulkan Video only when the
`ANV_DEBUG` environment variable names `video-decode` and
`video-encode` (Mesa 26.3.1, `anv_physical_device.c`). Without them the
device has no video extension and no video queue, so the GPU pipeline
(ADR 0041) is off on every Intel machine and transcodes go to ffmpeg. A
tester on an Arc A310 met this. Mesa reads the variable once, when the
process creates its first Vulkan instance: in Foxden that is the GPU
probe at start-up. Mesa keeps it behind a debug variable because it
does not count ANV's video as finished.

## Decision

- `transcoding.toml` gets `IntelVulkanVideo`, off by default. The user
  decided on 2026-12-19 that the server offers the switch but does not
  set it on its own.
- When it is on, `main` adds the two words to `ANV_DEBUG` and keeps any
  words already set (`foxden_gpu::anv_debug::with_video`). It does so
  after reading the configuration and before the async runtime starts:
  setting a variable is sound only while no other thread reads the
  environment. A change takes a restart, as the probe runs only then.
- Setting `ANV_DEBUG` in the service's environment still works without
  the setting.
- Whether the setting is on or not, the start-up log names the switch
  when an ANV device shows no video (`GpuError::VideoSwitchedOff`) or
  decodes without encoding (docs/pitfalls.md).

## Consequences

Intel users turn on the GPU pipeline from Foxden's own settings rather
than the service's environment. The setting has no effect on AMD,
NVIDIA or Intel GPUs Mesa does not encode on (Xe2 and newer, which stay
decode-only). The jobs the GPU declines, or fails, still go to ffmpeg
(`FallbackPolicy`). A Mesa that makes video default would make the
setting a no-op rather than wrong.
