# PROGRESS

Two sections only: where the project stands and what comes next. Finished
work goes to `HISTORY.md`, lasting facts to `docs/` (see AGENTS.md).

## State
Phase 5 (native probe, `jf-probe`) is in progress. MP4, Matroska/WebM, WAV,
FLAC, MP3/MP2 and Ogg are read natively; AVI, MPEG-TS and ASF fall back to
ffprobe (ADR 0009). P5.4a–f read codec headers: video (H.264, HEVC with
Dolby Vision, AV1, VP9, MPEG-1/2, MPEG-4 part 2), decoded picture sizes,
and audio (AAC, AC-3/E-AC-3 with Atmos, MPEG audio, FLAC, ALAC, Opus,
Vorbis, PCM, core-only DTS, TrueHD/MLP with Atmos), all matching jellyfin-ffmpeg 7.1.4's
ffprobe on the fixtures in `testdata/media` (`tests/probe_fixtures.rs`).
Known gaps: MP4 `r_frame_rate` for irregular sample durations, Matroska
mastering/content-light side data, implicit HE-AAC; DTS with core
extensions or an extension substream (DTS-ES, 96/24, DTS-HD, DTS:X)
falls back to ffprobe. P5.5a–b map a probe result to the domain
`MediaInfo`/`MediaStream` (jf-core) as Jellyfin's `ProbeResultNormalizer`
does (people and music tags still missing); the
HDR10+ flag needs first-frame side data that neither backend gives yet.
Phase 4 is done; ADR 0010 (remote channels via rustpiped)
is accepted for P20.9.

## Next
P5.5c (PLAN.md, Phase 5): people and audio tags. Domain `Person` with
`PersonKind` and provider ids in jf-core; `SetAudioInfoFromTags`
(composer, conductor, lyricist, performer regex `(?<name>.*) \((?<instrument>.*)\)`
with invariant `ToTitleCase`, writer, arranger, engineer, mixer, remixer;
album artists falling back to artists; track/disc `N/M`; studios from
organization, ensemble, publisher, label; MusicBrainz ids, first of
`/`-separated), WTV `WM/MediaCredits` actors, the `iTunMOVI` plist
(studio, screenwriters, producers, directors; the last key is never
processed and each key replaces People). Sources in `.agent-tmp/jfsrc/`.
Phase 5 ends there: check in with the user.
