# PROGRESS

Two sections only: where the project stands and what comes next. Finished
work goes to `HISTORY.md`, lasting facts to `docs/` (see AGENTS.md).

## State
Phase 6 (local metadata, jf-library `metadata`) has started: P6.1 reads
the NFO fields common to every item kind into `NfoData`.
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
P6.2 (PLAN.md, Phase 6): series, season and episode NFOs on top of
`metadata::apply_common` and `parse_roots`. Sources
`.agent-tmp/jfsrc/xbmc/{SeriesNfoParser,SeasonNfoParser,EpisodeNfoParser}.cs`
(fetched from GitHub at v10.11.11). `tvshow.nfo`: legacy `<id>`, `<status>`,
`<enddate>`; `season.nfo`: `<seasonnumber>`; episodes: `<season>`,
`<episode>`, `<episodenumberend>`, airs-before/after, and multi-episode
files as several `<episodedetails>` roots (first index, max end, names
joined with " / "). Fixtures `sonarr-tvshow.nfo`, `sonarr-episode.nfo`,
`sonarr-multi-episode.nfo`; no `season.nfo` fixture (the user may add
one).
