# 0008. JPEG XL for images

## Context

Artwork is most of a page's bytes. Chrome (155) and Firefox (158) now
decode JPEG XL by default; Safari partly; Edge and Samsung Internet not.
JPEG XL can recompress a JPEG losslessly (about 20% smaller, exactly
reversible). Jellyfin's API `ImageFormat` has no JXL value, so official
apps never ask for it.

## Decision

- jf-images can output JPEG XL besides JPEG, PNG and WebP. JPEG artwork
  served at its own size is recompressed losslessly; resized images and
  non-JPEG sources are encoded from pixels at high quality.
- JXL is sent only to clients that ask: our web client via `<picture>`
  with a JXL source and fallbacks, and API image requests without an
  explicit `format` whose `Accept` lists `image/jxl` (ADR 0005). Other
  clients get exactly Jellyfin's formats.
- Users' media files and sidecar artwork are never rewritten; JXL lives in
  the image cache only.
- Encoder: libjxl through `jpegxl-rs` (GPL-3.0-or-later, libjxl
  BSD-3-Clause, vendored build). The pure-Rust `jxl-encoder` is AGPL-3.0
  and is not used unless that licence is accepted.

## Consequences

Smaller artwork for most browsers; a C++ build dependency (libjxl); cache
entries per format; Safari, Edge and Samsung users get WebP or JPEG.
