# 0040. Native audio codecs in jf-audio, gated by a harness

## Context

Phase 17 adds native audio decoders and encoders (section 3.2: each
behind our own trait, enabled only after passing a conformance harness).
They need a home below jf-media, and the harness needs floors that a
codec must meet before the backend chain may use it.

## Decision

- A new L1 crate, `jf-audio` (depends on jf-core only), holds the codec
  traits, one module per wrapped codec, and the signal comparison.
  Demuxing stays in jf-probe; jf-media joins the two.
- A decoder passes when, against jellyfin-ffmpeg 7.1.4's decode of the
  same stream: a lossless codec (PCM, FLAC, ALAC, TrueHD/MLP) is bit
  exact; a lossy one reaches its codec's SNR floor (60 dB unless the
  floor table gives a lower one with its reason, such as decoder-side
  dither) after the best lag within two frames, and the lengths differ
  by less than one frame.
- An encoder passes when jellyfin-ffmpeg decodes its output: lossless
  bit exact; lossy no more than 1 dB below jellyfin-ffmpeg's own encoder
  at the same bit rate, the bit rate within 10 %.
- `cargo xtask codec-status` writes the results to
  `docs/codec-status.md`; only codecs listed as enabled there are used.

## Consequences

Codec crates can be swapped one module at a time. Without
jellyfin-ffmpeg the harness skips, so the status file is made on a
machine that has it.

## Notes

- P17.2d (2026-12-08): for Opus the reference is jellyfin-ffmpeg's
  libopus decoder (`-c:a libopus`), the RFC 6716 reference
  implementation. ffmpeg's own Opus decoder, its default, runs up to two
  samples off libopus on mono, SILK and surround streams (about 20 dB),
  where two independent Rust ports of libopus (`opus-decoder`,
  `opus-pure`) both agree with libopus. `jf_audio::reference_decoder`
  names such exceptions.

