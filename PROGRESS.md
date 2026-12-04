# PROGRESS

Two sections only: where the project stands and what comes next. Finished
work goes to `HISTORY.md`, lasting facts to `docs/` (see AGENTS.md).

## State
Phase 5 (native probe, `jf-probe`) is in progress. MP4, Matroska/WebM, WAV,
FLAC, MP3/MP2 and Ogg are read natively; AVI, MPEG-TS and ASF fall back to
ffprobe (ADR 0009). P5.4a–e read codec headers: video (H.264, HEVC with
Dolby Vision, AV1, VP9, MPEG-1/2, MPEG-4 part 2), decoded picture sizes,
and audio (AAC, AC-3/E-AC-3 with Atmos, MPEG audio, FLAC, ALAC, Opus,
Vorbis, PCM, DTS core bit rate), all matching jellyfin-ffmpeg 7.1.4's
ffprobe on the fixtures in `testdata/media` (`tests/probe_fixtures.rs`).
Known gaps: MP4 `r_frame_rate` for irregular sample durations, Matroska
mastering/content-light side data, implicit HE-AAC, DTS/TrueHD profiles
and layouts. Phase 4 is done; ADR 0010 (remote channels via rustpiped)
is accepted for P20.9.

## Next
P5.4f (PLAN.md, Phase 5): DTS and TrueHD. DTS: the core header's audio
mode/LFE and extension flags, then the extension substream (EXSS) after
the core frame, for ffmpeg's profiles (DTS, DTS-ES, DTS 96/24, DTS-HD
HRA, DTS-HD MA, DTS Express, DTS-HD MA + DTS:X [IMAX]) and layouts
(`dca_set_channel_layout`); sources `dca_core.c`, `dca_exss.c`,
`dca_xll.c`, `dcadec.c`. TrueHD/MLP: the major sync header
(`ff_mlp_read_major_sync`): layout, depth, "Dolby TrueHD + Dolby Atmos".
Fixtures `dts_51.mka` and `truehd_51.mka` exist (core-only DTS); add
`dts`/`truehd` to `CODEC_FIELDS`. Then P5.5 (the normalizer).
