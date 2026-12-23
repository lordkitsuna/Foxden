# 0077. Unsafe calls to libwebp in foxden-images

## Context

The resized-image cache (P9.2b1) serves WebP to clients that ask for it.
The `image` crate writes lossless WebP only, several times larger than
Jellyfin's lossy output for photos and posters. No safe Rust crate
encodes lossy WebP; libwebp is the reference encoder. Section 3.2 of
`docs/architecture.md` lets an FFI module allow `unsafe_code` only with
an ADR, and `webp_encoder.rs` had none (found by the 2026-12-22 audit).

## Decision

- `foxden-images/src/webp_encoder.rs` alone allows `unsafe_code`, for
  three calls through `libwebp-sys` 0.14 (MIT; it builds libwebp,
  BSD-3-Clause, from its vendored source): `WebPEncodeRGB` or
  `WebPEncodeRGBA`, then `WebPFree`.
- Before the call it checks the size against `WEBP_MAX_DIMENSION` and
  the buffer against `height` rows of `width × channels` bytes; the
  output is copied into a `Vec` and freed once, also when empty.

## Consequence

The unsafe surface is one function of about forty lines, with a
`SAFETY` comment per block. Replacing it needs a safe lossy WebP encoder
in Rust; until then, a libwebp update comes with `libwebp-sys`.
