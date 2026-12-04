# PROGRESS

Two sections only: where the project stands and what comes next. Finished
work goes to `HISTORY.md`, lasting facts to `docs/` (see AGENTS.md).

## State
Phase 5 (native probe, `jf-probe`) is in progress. MP4, Matroska/WebM, WAV,
FLAC, MP3/MP2 and Ogg are read natively; AVI, MPEG-TS and ASF fall back to
ffprobe (ADR 0009). P5.4a–d read video bitstream headers (H.264, HEVC with
Dolby Vision, AV1, VP9, MPEG-1/2, MPEG-4 part 2) and decoded picture sizes,
all matching jellyfin-ffmpeg 7.1.4's ffprobe on the fixtures in
`testdata/media` (`tests/probe_fixtures.rs`). Known gaps: AC-3/E-AC-3
stream bit rate (`BITSTREAM_GAPS`), MP4 `r_frame_rate` for irregular
sample durations, Matroska mastering/content-light side data. Phase 4 is
done; ADR 0010 (remote channels via rustpiped) is accepted for P20.9.

## Next
P5.4e, audio headers (PLAN.md, Phase 5): the fields ProbeResultNormalizer
reads for audio streams — `profile` (AAC object types, DTS variants),
`channel_layout`, `bits_per_sample`/`bits_per_raw_sample`, `sample_fmt`
where printed, and the AC-3/E-AC-3 `bit_rate` gap. Sources: the AAC
AudioSpecificConfig (MP4 `esds`, Matroska CodecPrivate), the first frame
for AC-3/E-AC-3/DTS/TrueHD/MLP, and ffmpeg 7.1's parsers and decoders for
which values ffprobe prints (fetch sources into `.agent-tmp/ffsrc/`).
Add fixtures to `scripts/gen-probe-fixtures.sh` (unique stems; the test
fails on any clip it does not list), add audio codecs to `CODEC_FIELDS`,
mutation-check, then P5.5 (the normalizer).
