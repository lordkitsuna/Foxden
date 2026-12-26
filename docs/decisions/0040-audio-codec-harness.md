# 0040. Native audio codecs in foxden-audio, gated by a harness

## Context

Phase 17 adds native audio decoders and encoders (section 3.2: each
behind our own trait, enabled only after passing a conformance harness).
They need a home below foxden-media, and the harness needs floors that a
codec must meet before the backend chain may use it.

## Decision

- A new L1 crate, `foxden-audio` (depends on foxden-core only), holds the codec
  traits, one module per wrapped codec, and the signal comparison.
  Demuxing stays in foxden-probe; foxden-media joins the two.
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
  `opus-pure`) both agree with libopus. `foxden_audio::reference_decoder`
  names such exceptions.
- P17.3a (2026-12-09): AC-3 and E-AC-3 decoders differ from
  jellyfin-ffmpeg by the dither each adds to zero-bit mantissas (A/52
  `dithflag`; jellyfin-ffmpeg's encoder sets it on every channel). On a
  5.1 clip with noise the difference is flat across the spectrum (about
  41 to 45 dB in every band from 0 to 24 kHz, whatever the signal there),
  while the LFE channel, which is never dithered, matches at 108 dB:
  noise, not a decoding error. Their floor is 30 dB.
- P17.7c (2026-12-09), at the user's direction: only the API has to
  match Jellyfin, so a lossy encoder has to be undamaged, not alike.
  The lossy encoder floor ("1 dB of jellyfin-ffmpeg's encoder, the bit
  rate within 10 %") is replaced by damage checks against
  jellyfin-ffmpeg's encoder at the same bit rate: the same lag, a length
  within a frame of its length, the worst channel within 3 dB and the
  worst 1024-frame block within 6 dB of its own (one damaged frame
  shows there, not in an average), a bit rate at most 10 % above the
  target or its own (spending less is allowed), and at least 4 times
  real time in thread CPU time. Lossy cases run on two signals, the
  steady tones and struck notes with sharp attacks.

- 2026-12-18: native AC3 and DTS decoding are switched off; ffmpeg
  decodes those streams (the job goes to ffmpeg). Real recordings from
  a large library showed faults the harness's synthetic clips cannot:
  oxideav-ac3 decodes some broadcast AC3 frames out of step (loud noise
  to the end of the frame, about one frame in ten seconds on one
  episode, the same in 0.0.13), and oxideav-dts decodes DTS and DTS-HD
  tracks about 30 dB too loud. E-AC3, which shares oxideav-ac3's bit
  allocation, decoded two real tracks (5.1 and stereo) cleanly and
  stays on. Turning a codec on also takes real recordings decoding as
  ffmpeg decodes them (docs/pitfalls.md).
- 2026-12-18, later: DTS decoding is on again with oxideav-dts 0.0.4,
  which fixes the level (its scale followed the header's source
  resolution); two real tracks, DTS and DTS-HD MA's core, decode as
  ffmpeg decodes them. AC3 waits for oxideav-ac3 issue 23.
- 2026-12-26: AC3 decoding is on again with oxideav-ac3 0.0.14, which
  fixes issue 23: a whole broadcast episode decodes as ffmpeg decodes
  it, no frame out of step (docs/pitfalls.md has the figures).
