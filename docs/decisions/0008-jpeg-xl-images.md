# 0008. JPEG XL for images

## Context

Artwork is most of a page's bytes. Chrome (155) and Firefox (158) now
decode JPEG XL by default; Safari partly; Edge and Samsung Internet not.
JPEG XL can recompress a JPEG losslessly (about 20% smaller, exactly
reversible). Jellyfin's API `ImageFormat` has no JXL value, so official
apps never ask for it.

## Decision

- foxden-images can output JPEG XL besides JPEG, PNG and WebP. JPEG artwork
  served at its own size is recompressed losslessly; resized images and
  non-JPEG sources are encoded from pixels at high quality.
- JXL is sent only to clients that ask: our web client via `<picture>`
  with a JXL source and fallbacks, and API image requests without an
  explicit `format` whose `Accept` lists `image/jxl` (ADR 0005). Other
  clients get exactly Jellyfin's formats.
- Users' media files and sidecar artwork are never rewritten; JXL lives in
  the image cache only.
- JXL support is a build-time choice (user decision 2026-11-19), Cargo
  features of the server: `jxl-libjxl` (libjxl via `jpegxl-rs`,
  GPL-3.0-or-later bindings, BSD-3-Clause library, vendored C++ build;
  default), `jxl-rust` (pure-Rust `jxl-encoder`, AGPL-3.0), or neither
  (`--no-default-features`: no JXL at all, images as in Jellyfin). Enabling
  both is a compile error. A `jxl-rust` build is covered by the AGPL's
  network clause: it shows a source link and states its licence on the
  About page; `deny.toml` allows AGPL-3.0 for that crate only.

## Consequences

Smaller artwork for most browsers; cache entries per format; Safari, Edge
and Samsung users get WebP or JPEG. Three build variants to test (CI
builds each); the C++ toolchain is needed only for `jxl-libjxl`.
