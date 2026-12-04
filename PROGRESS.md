# PROGRESS

Two sections only: where the project stands and what comes next. Finished
work goes to `HISTORY.md`, lasting facts to `docs/` (see AGENTS.md).

## State
Phase 6 (local metadata, jf-library `metadata`) is in progress: P6.1
reads the NFO fields common to every item kind into `NfoData`; P6.2 reads
`tvshow.nfo`, `season.nfo` and episode NFOs (multi-episode included);
P6.3 reads movie and music video NFOs with collections; P6.4a reads
`artist.nfo` and `album.nfo`; P6.4b1 keeps raw tag fields (`ProbeResult::raw_tags`)
for ATL-style music tag reading (ADR 0013).
Phase 5 (native probe, `jf-probe`) is done. MP4, Matroska/WebM, WAV,
FLAC, MP3/MP2 and Ogg are read natively; AVI, MPEG-TS and ASF fall back to
ffprobe (ADR 0009). P5.4a–f read codec headers: video (H.264, HEVC with
Dolby Vision, AV1, VP9, MPEG-1/2, MPEG-4 part 2), decoded picture sizes,
and audio (AAC, AC-3/E-AC-3 with Atmos, MPEG audio, FLAC, ALAC, Opus,
Vorbis, PCM, core-only DTS, TrueHD/MLP with Atmos), all matching jellyfin-ffmpeg 7.1.4's
ffprobe on the fixtures in `testdata/media` (`tests/probe_fixtures.rs`).
Known gaps: MP4 `r_frame_rate` for irregular sample durations, Matroska
mastering/content-light side data, implicit HE-AAC; DTS with core
extensions or an extension substream (DTS-ES, 96/24, DTS-HD, DTS:X)
falls back to ffprobe. P5.5 maps a probe result to the domain
`MediaInfo`/`MediaStream` (jf-core) as Jellyfin's `ProbeResultNormalizer`
does, people and music tags included; the
HDR10+ flag needs first-frame side data that neither backend gives yet.
Phase 4 is done; ADR 0010 (remote channels via rustpiped)
is accepted for P20.9.

## Next
P6.4b2 (PLAN.md, Phase 6; ADR 0013): the ATL view built from
`ProbeResult::raw_tags`: tag priority (ID3v2, APE, native, ID3v1; MP4
native first), ATL's field maps per format, text decoding (ID3v2
encodings, v2.4 null-separated multi-values, v2.3 kept whole), values
joined with U+001F, `MetadataHolder.Date` rules, track/disc via
`ParseFirstIntegerPart`, additional-field keys (TXXX description,
uppercased Vorbis/APE names, MP4 `----` name, Matroska
`<target>.<lowercase name>`), lyrics. Notes: docs/research/atl-tag-reading.md;
ATL source: clone tag 7.09 into `.agent-tmp/atl` if missing. Not covered
natively: WAV tags (WAV with ID3 goes to ffprobe), APE outside MP3.
