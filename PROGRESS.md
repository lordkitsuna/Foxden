# PROGRESS

Two sections only: where the project stands and what comes next. Finished
work goes to `HISTORY.md`, lasting facts to `docs/` (see AGENTS.md).

## State
Phase 6 (local metadata, jf-library `metadata`) is in progress: P6.1
reads the NFO fields common to every item kind into `NfoData`; P6.2 reads
`tvshow.nfo`, `season.nfo` and episode NFOs (multi-episode included);
P6.3 reads movie and music video NFOs with collections; P6.4a reads
`artist.nfo` and `album.nfo`; P6.4b1 keeps raw tag fields (`ProbeResult::raw_tags`)
P6.4b2 reads them the way ATL does (`metadata::atl_track`, ADR 0013);
P6.4b3 ports `AudioFileProber.FetchDataFromTags` (`metadata::read_audio_tags`);
P6.5 finds local artwork (`metadata::local_images`, `episode_images`).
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
P6.6 (PLAN.md, Phase 6): merge rules: NFO + filename fallback + DB
overrides/locks → item fields, with a test table of precedence cases.
Inputs ready: `NfoData` and the per-kind NFO structs, `AudioTags` (with
Jellyfin's replace-or-fill rules from `AudioFileProber`: `ReplaceAllMetadata`,
locked fields Cast/Name/Genres, existing values), `MediaInfo`'s
`EmbeddedMetadata`, `LocalImage`s. Read how Jellyfin merges local
metadata (`MediaBrowser.Providers/Manager/MetadataService.cs`,
`ProviderUtils.MergeBaseItemData`) before designing. Phase 6 ends after
P6.6: check in with the user.
