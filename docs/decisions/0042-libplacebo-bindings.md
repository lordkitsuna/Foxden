# 0042. libplacebo bindings generated at build time

## Context

The GPU pipeline uses libplacebo (LGPL-2.1-or-later) for scaling, colour
conversion, tone mapping and overlays (PLAN Phase 16). Its structures
change between API versions (`pl_render_params` gains fields), and the
shared library is named after its API version (`libplacebo.so.387`).
Committed bindings would match one version and be undefined behaviour
on any other.

## Decision

- `foxden-placebo-sys` (L1, no internal dependencies) links the system
  libplacebo dynamically, found with pkg-config (7.349 or newer), and
  generates its bindings with bindgen at build time from `wrapper.h`.
  Building it needs libplacebo's headers and libclang.
- C enums become newtypes, never Rust enums, so an unlisted value is not
  undefined behaviour.
- `unsafe` is allowed in this crate. The raw bindings are in `ffi`; small
  wrappers own the handles and destroy them on drop: `PlaceboLog`, and
  `PlaceboGpu` (P16.4; it replaced the borrowing `PlaceboVulkan` and
  `Renderer`), which owns a device (made by libplacebo or imported), its
  renderer and the log, and drops them in that order.
  libplacebo's log goes to `tracing` (target `libplacebo`).
- foxden-gpu uses it under its `vulkan` feature (from P16.4).

## Consequences

The bindings always match the linked library. Workspace builds need
libplacebo and libclang; `foxden-server --no-default-features` does not.
Function-like macros (`PL_VK_MIN_VERSION`) are not bound; the versioned
`pl_log_create_<API>` symbol is re-exported as `pl_log_create`.
