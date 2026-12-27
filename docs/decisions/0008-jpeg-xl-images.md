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
  features of the server: `jxl-rust` (pure-Rust `jxl-encoder`, AGPL-3.0;
  default since 2026-12-26), `jxl-libjxl` (libjxl via `jpegxl-rs`,
  GPL-3.0-or-later bindings, BSD-3-Clause library, vendored C++ build), or
  neither (`--no-default-features`: no JXL at all, images as in Jellyfin).
  Enabling both is a compile error. A `jxl-rust` build is covered by the
  AGPL's network clause: it shows a source link and states its licence on
  the About page; a release build without `FOXDEN_SOURCE_URL` does not
  compile, and the Arch package sets it to the commit built. `deny.toml`
  allows AGPL-3.0 for that crate only. Foxden itself stays GPL-3.0-only:
  GPLv3 section 13 allows combining it with AGPLv3 code.

## Consequences

Smaller artwork for most browsers; cache entries per format; Safari, Edge
and Samsung users get WebP or JPEG. Three build variants to test (CI
builds each); the C++ toolchain is needed only for `jxl-libjxl`.

## Update 2026-12-26: the pure-Rust backend by default

User decision: `jxl-rust` became the default, so a default build needs
no C++ toolchain or vendored libjxl. Measured first (P34.1; jxl-encoder
0.4.1 against libjxl 0.13, both at effort 7 on one thread as Foxden
calls them; the repository's poster and backdrop fixtures, the README
screenshots, and 41 JPEGs from five encoders):

- Encoded from pixels, at equal SSIMULACRA2: 2.6% smaller on average
  (0.83 to 1.15 per image), about as fast, a fifth less memory.
- Lossless from pixels (quality 100): 2% larger, 2.5 times slower.
- JPEG recompression: every file rebuilt bit for bit, 0.1 to 0.5%
  smaller, 4 to 9 times slower (a 2000x3000 poster: 0.3 s against
  0.08 s, once per cached image), under half the memory.

Cache entries made by either backend stay valid: the cache name holds
the request and the format, not the backend.
