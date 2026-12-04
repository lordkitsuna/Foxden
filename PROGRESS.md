# PROGRESS

Two sections only: where the project stands and what comes next. Finished
work goes to `HISTORY.md`, lasting facts to `docs/` (see AGENTS.md).

## State
Phase 7 (library scanning) is in progress: P7.0 gives jf-db a scan
write path: batch saves (`ItemRepository::save_many`) and ancestor writes
(`save_ancestors`, subtree moves in `set_ancestors`) that rewrite only
changed rows, so an unchanged rescan writes nothing.
P7.1a stores libraries as rows (ADR 0014): jf-core `Library`,
`LibraryType`, `LibraryOptions` (Jellyfin's defaults), `LibraryRepository`.
P7.1b adds the jf-library `VirtualFolders` service and the 8
`/Library/VirtualFolders` endpoints (`refreshLibrary` waits for P7.6;
removing a library does not yet remove its items).
P7.2a ports the resolver ignore rules (`jf_library::ignore`).
P7.2b walks media folders into a `FolderTree` (`jf_library::walk`).
P7.3 resolves movies in a walked movies library (`resolve::resolve_movies`).
P7.4 resolves series, seasons and episodes (`resolve::resolve_series`).
P7.5 resolves artist and album folders and tracks (`resolve::resolve_music`).
Phase 6 (local metadata, jf-library `metadata`) is done: NFO readers for
every item kind (P6.1–P6.4a), embedded audio tags read the way ATL does
on jf-probe's own tag readers (P6.4b, ADR 0013) and mapped like
`AudioFileProber`, local artwork discovery (P6.5), and the merge rules
(P6.6: `metadata::merge`, `apply_local_metadata`, `apply_audio_tags`;
the NFO's season number beats the path's, PLAN section 1). Known gaps:
WAV tags, APE tags outside MP3, LRC A2 beats, no Lidarr or `season.nfo`
fixtures yet.
Phase 5 (native probe, `jf-probe`) is done. MP4, Matroska/WebM, WAV,
FLAC, MP3/MP2 and Ogg are read natively; AVI, MPEG-TS and ASF fall back to
ffprobe (ADR 0009). Codec headers match jellyfin-ffmpeg 7.1.4's ffprobe
on the fixtures in `testdata/media`. Known gaps: MP4 `r_frame_rate` for
irregular sample durations, Matroska mastering/content-light side data,
implicit HE-AAC, the HDR10+ flag; DTS with core extensions or an
extension substream falls back to ffprobe. P5.5 maps a probe result to
the domain `MediaInfo`/`MediaStream` (jf-core).
Phase 4 is done; ADR 0010 (remote channels via rustpiped) is accepted
for P20.9. ADR 0012: wire shape stays exact, values parsed from user data
may be corrected.

## Next
P7.6 (PLAN.md, Phase 7): the scanner. Per library: walk each media
folder, resolve by library type (movies, tvshows, music; others later),
build `Item`s (Jellyfin ids via `ItemId::from_key`, links, presentation
keys, sort names), read NFOs/tags and merge (`metadata::apply_local_metadata`,
`apply_audio_tags`), probe new or changed files (size/mtime against
`item_files`), save with `save_many`/`save_ancestors` (unchanged rescans
write nothing), remove items whose files vanished (and items of removed
libraries), progress reporting, an unmatched-items report, and a
synthetic-library scan benchmark (PLAN 3.3). Too big for one step: plan
it as P7.6a-e in PLAN.md first (read `LibraryManager.ValidateMediaLibrary`,
`Folder.ValidateChildren`, `BaseItem` id/presentation-key code).
