# Codec conformance clips

Short Matroska files, one audio stream each, made by jellyfin-ffmpeg's
encoders from a signal richer than the probe fixtures' sine tones (two
tones per channel, a chirp, quiet noise) in the settings the native
decoders must handle (ADR 0040). The harness decodes each natively and
compares it with jellyfin-ffmpeg's decode at run time, so no oracle files
are kept; results are in `docs/codec-status.md`.

Made by `scripts/gen-codec-vectors.sh [ffmpeg-dir]` with jellyfin-ffmpeg
7.1.4 (release v7.1.4-3); a clip is made only when missing.
