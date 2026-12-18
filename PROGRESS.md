# PROGRESS

Two sections only: where the project stands and what comes next. Finished
work goes to `HISTORY.md`, lasting facts to `docs/` (see AGENTS.md).

## State
Phase 8 (Browse API) has started. P8.1 is split into a-d in PLAN.md.
P8.1a gives foxden-db `ItemQuery` the user's content restrictions
(`ContentRestrictions::for_user`) and the plain `/Items` filters
(`ValueFilters`, `RatingFilters`, `PresenceFilters`, likes, name ranges,
series status, ...), ADR 0015. P8.1b scores parental ratings
(`foxden_core::parental_rating`) and the scanner sets each item's inherited
rating and unrated kind (`build::assign_parental_ratings`).
P8.1c serves `GET /Items` and `GET /Users/{userId}/Items`
(`foxden_api::items_routes`, `ItemsRequest`, `DtoOptions`, a base
`BaseItemDto`); filters without stored data are accepted and ignored
(docs/wire-format.md, "Item lists").
P8.1d serves the resume list (`GET /UserItems/Resume`) and item user
data (`GET`/`POST /UserItems/{itemId}/UserData`, with the hidden
`/Users/{userId}/...` forms): foxden-core `UserItemData`, foxden-db
`UserDataRepository`, foxden-api `user_data_dto` (folder unplayed counts for
series, seasons and folders). Not yet: the `UserDataChanged` WebSocket
message after an update (sessions phase), counts for collections and
playlists (P8.7), series grouped across libraries.
P8.2a1 fills the requested DTO fields that come from the item alone
(`foxden_api::dto_fields`; by-name genre/studio ids and path substitution in
foxden-core). P8.2a2 adds the fields that come from related items
(`foxden_api::RelatedItems`: series/season names, album ids, artist items,
extras counts), loaded once per page. P8.2a3 adds the per-user parts
(`foxden_api::UserDataBatch`: user data, recursive and child counts, play
access, delete/download rights). The DTO builder lacks only images
(Phase 9), media sources/streams/chapters (Phase 10) and by-name counts
(P8.4).
P8.2b serves one item, the root folder, intros (always none), local
trailers, special features, favourites and likes
(`foxden_api::user_library_routes`, both URL forms via `UserItemTarget`).
P8.2c serves `GET /Items/Latest` (`foxden_api::latest_routes`: Jellyfin's
grouping and TV/music cutoff). P8.2d serves `/UserViews` and grouping
options (`foxden_api::user_views_routes`; grouped and preset views need
`UserView` items, not yet). P8.2 is done.
P8.3a serves a series' seasons and episodes (`foxden_api::tv_shows_routes`,
`episode_order`: specials within seasons, aired order); videos outside
season folders are not scanned (no virtual seasons, by choice). P8.3b serves next up and upcoming (`foxden_api::next_up_routes`;
next up runs per-series queries, to batch in P8.x). P8.3 is done.
P8.4a keeps by-name items (genres, music genres, studios, people,
by-name artists) after each full scan (`scan::refresh_by_name_items`).
P8.4b serves `/Genres`, `/MusicGenres`, `/Studios`, `/Persons` and their
items (`foxden_api::by_name_routes`, `ItemQuery::used_by`). P8.4c adds
`/Artists`, `/Artists/AlbumArtists` and `/Artists/{name}`. P8.4d serves
`/Years` and `/Years/{year}`. P8.4e serves `/Items/Filters` and
`/Items/Filters2`. P8.4 is done.
P8.5a serves `/Search/Hints` (`foxden_api::search_routes`; by-name items in
search via `ItemQuery::include_by_name`). P8.5b serves `/Trailers`,
`/Items/Suggestions` and `/Movies/Recommendations`. P8.5c serves the
instant mix routes (`foxden_api::instant_mix_routes`). P8.5 is done.
P8.6 is split into a-c in PLAN.md. P8.6a serves the played and unplayed
marks (`foxden_api::played_items_routes`, batch writes in
`UserDataRepository::mark_played`/`mark_unplayed`). P8.6b serves display
preferences (`foxden_api::display_preferences_routes`, table
`display_preferences`). P8.6c applies playback reports to user data
(`foxden_api::playback_report_routes`, `foxden_core::ResumeSettings`); the session
side waits for P14.2. P8.6 is done.
P8.7 is split into a-e in PLAN.md. P8.7a stores playlist and collection
children and playlist sharing in rows (ADR 0016: `linked_children`,
`playlist_access`, `playlist_shares`). P8.7b serves playlists and their
sharing (`foxden_api::playlist_routes`, `playlist_items`). P8.7c serves their
items (`foxden_api::playlist_item_routes`). P8.7d serves collections
(`foxden_api::collection_routes`; the Collections library is a row,
`foxden_library::collections_library`). P8.7e1 shows playlists and collections
only to users who may see them and lists their items under
`/Items?parentId=`. P8.7e2 adds the playlists view, linked item counts and
played state, and played marks over linked items. P8.7e3 collapses movies
and series into collections when the server groups them and rates
collections from their items. P8.7 is done.
P8.x1 checks that list endpoints run a constant number of statements
(`tests/query_counts.rs`); next up is batched. P8.x2 reviewed the query
plans on a 5000-item library (`docs/performance.md`): no index changes.
Phase 8 is done; M2 checked in with the user (2026-12-05), who also
dropped multiple versions (ADR 0017).
Phase 9 (images) has started; P9.1 is split into a-d. P9.1a stores each
item's local artwork on scans (`Item::images`, `item_images`). P9.1b sends
image tags in item DTOs (`foxden_api::image_tags`). P9.1c saves the cover art
embedded in tracks to `<cache>/extracted-audio-images` as their primary
image (`build::audio_cover`, foxden-probe `ProbeResult::pictures`). P9.1d
stores the images NFOs name (`build::apply_nfo_artwork`; URLs are fetched
in P9.3); each image records its `ImageSource`. P9.1e saves the pictures
embedded in videos (Matroska image attachments, MP4 cover art) as their
primary, backdrop and logo images (`build::video_images`). P9.1 is done.
P9.2 is split into a-c in PLAN.md. P9.2a reads image sizes and blurhashes
on scans (foxden-images `ImageFacts`, own BlurHash encoder;
`build::read_image_facts`) and sends `PrimaryImageAspectRatio`. P9.2b is
split into b1 and b2. P9.2b1 processes images (foxden-images
`ImageProcessor`: Jellyfin's sizes, output format choice, JPEG/PNG and
lossy WebP via libwebp, the resized-image cache, keep-the-original
rules). P9.2b2 draws the overlays (`foxden_images::Overlays`: blur,
background colour, foreground layer, played bar, unplayed badge). P9.2c
adds JPEG XL output (ADR 0008): `foxden_images::JxlEncoder` with a libjxl
backend (`jxl-libjxl`, the server's default feature) and a pure-Rust one
(`jxl-rust`), or none; JPEGs at their own size are recompressed
losslessly. P9.2 is done.
P9.3 is split into a and b. P9.3a serves the item image routes and the
image list (`foxden_api::image_routes`, `image_request`, `ImageService`:
processing on blocking threads, `ParallelImageEncodingLimit` at once).
P9.3b fetches NFO image URLs on first request (foxden-providers
`RemoteImageFetcher`, reqwest on rustls with ring), storing their sizes
and blurhashes and removing images gone from every URL. P9.3 is done.
P9.4 is split into a-d. P9.4a serves user profile images
(`foxden_api::user_image_routes`, `UserDto.PrimaryImageTag`). P9.4b1 serves
by-name images (`foxden_api::by_name_image_routes`, `by_name_routes::find_by_name`,
`image_routes::serve_item`). P9.4b2 gives people photos from NFO actor
thumbs (`item_people.image_url`, `set_missing_person_photos` after by-name
refreshes) and sends them with people in item DTOs. P9.4c is split into
c1 and c2 (ADR 0018: image edits never touch media folders). P9.4c1 takes
item image uploads and deletes uploads (`foxden_api::item_image_edit_routes`,
`image_upload`; source `Uploaded`, kept by scans and winning its kind).
P9.4c2 hides deleted library artwork (`HiddenImage`, table
`hidden_images`, scans leave it out) and reorders backdrops. P9.4d
serves, takes and deletes the splashscreen (`foxden_api::splashscreen_routes`).
P9.4 is done; Phase 9 is done.
Phase 10 (playback I) has started; the user approved smarter playback
decisions with a safe retry on failure (ADR 0019, PLAN P10.6). P10.1
ports the device profile checks to foxden-media (`container_helper`,
`condition_processor`, `profile_matching`) over foxden-media's own
`DeviceProfile` model (foxden-api will convert the DTOs). P10.2a adds the
decision model (`MediaSource`, `MediaOptions`, `StreamInfo`,
`TranscodeReasons`, video range) and `StreamBuilder::optimal_audio_stream`.
P10.2b adds subtitle delivery (`subtitle_decision::subtitle_profile`,
the default subtitle stream). P10.2c adds
`StreamBuilder::optimal_video_stream` (direct play ranking, direct
stream, transcoding profile choice, stream limits). P10.2d runs Jellyfin's
278 `StreamBuilderTests` cases (`crates/foxden-api/tests/stream_builder.rs`)
through `foxden_api::device_profile_dto`; all pass. P10.2 is done.
P10.3a stores probed streams, chapters and attachments
(`ItemRepository::save_media`, `media_of`; migration 0017 makes every
file probe once more). P10.3b1 builds media sources from items and
their streams with the user's track preferences
(`foxden_media::static_media_source`, `media_stream_selector`) and stores
`HasSubtitles` and the MPEG-TS timestamp per file. P10.3b2 fills the
`MediaSources`, `MediaStreams` and `Chapters` DTO fields
(`foxden_api::media_source_dto`, `MediaBatch`). P10.3c builds stream and
subtitle URLs (`foxden_media::stream_url`). P10.3d serves `PlaybackInfo`
(`foxden_api::media_info_routes`, `playback_info`: the device decision on
each source), live stream open/close (no live streams yet) and the
bitrate test. P10.3e answers the video version endpoints as ADR 0017
says (`foxden_api::video_version_routes`). P10.3 is done.
P10.4 is split into a-c in PLAN.md. P10.4a adds Jellyfin's MIME types
(`foxden_core::mime_types`, the MimeTypes package's table generated by
`scripts/gen-mime-types.py`), the progressive stream request
(`foxden_api::StreamRequest`) and the static part of `GetStreamingState`
(`foxden_api::static_stream`: item, source, output container, content type).
P10.4b serves static streams (`foxden_api::stream_routes`, `file_response`:
ASP.NET's range and conditional handling); ADR 0020 makes them require a
token. Non-static streams answer 500 until Phase 12.
P10.4c serves `/Audio/{itemId}/universal` (static only;
`foxden_api::universal_audio_routes`), `/Items/{itemId}/File` and
`/Items/{itemId}/Download` (`foxden_api::item_file_routes`). P10.4 is done.
P10.5 adds the first `/foxden/` routes (`FOXDEN_ROUTE_TABLES`, extension switches
in `extensions.toml`): `/foxden/Playback/StereoDownmix`, a per-user,
per-device preference (table `stereo_downmix_devices`) that makes
playback decisions treat the device as stereo-only
(`foxden_media::stereo_downmix`); the mixing itself comes with Phase 12. It
also corrects Jellyfin's empty audio candidate list (docs/wire-format.md).
P10.6 is split into a-f in PLAN.md. P10.6a records every playback
decision (table `playback_decisions`, `playback_info::record_decisions`,
`DecisionOutcome`) and lists them at `/foxden/Playback/Decisions`.
P10.6b adds the compatible audio track layer (`foxden_media::compatible_audio`,
`playback_info::apply_layers`, switch `CompatibleAudioTrack`).
P10.6c adds the safe retry (`foxden_api::safe_retry`, table
`learned_device_limits`, `/foxden/Playback/LearnedLimits`): failed bolder
decisions teach the device, which then gets the faithful decision for
media like it.
P10.6d keeps the video for copying in transcodes needed only for the
audio (`foxden_media::video_copy`, switch `VideoCopy`).
P10.6e is split into e1 and e2. P10.6e1 measures the peak bitrate in
foxden-probe (`ProbeResult::peak_bitrate`, `BitrateBuckets`; MP4 sample
tables, Matroska clusters).
P10.6e2 stores it per file (migration 0022, files probe again) and checks
bitrate limits against it (`MediaOptions::use_peak_bitrate`, switch
`PeakBitrate`, recorded as layer `PeakBitrate`).
P10.6f adds administrators' per-device overrides
(`foxden_api::device_override`, `/foxden/Playback/DeviceOverrides`, switch
`DeviceOverrides`). P10.6 is done; Phase 10 is done.
Phase 11 (playback II) has started; P11.1 is split into a-c in PLAN.md.
P11.1a reads the first video track's keyframes in foxden-probe
(`ProbeResult::keyframes`, foxden-core `KeyframeData`: Matroska Cues or
keyframe blocks, MP4 sync samples at presentation times). P11.1b stores
them per item on scans (migration 0024 `item_keyframes`, files probe
again; `ItemRepository::save_keyframes`/`keyframes_of`, at most 100 000
per file). P11.1c plans HLS segments and writes the main playlist
(foxden-media `SegmentPlan`, `MainPlaylistRequest`; Jellyfin's generator
tests pass). P11.1 is done. P11.2 is split into a-e in PLAN.md. P11.2a
reads Matroska frames (foxden-probe `MatroskaDemuxer`, `Packet`: lacing,
header stripping and zlib, block groups, seeking by Cues or cluster
timestamps), matching ffprobe's packets. P11.2b reads MP4 samples
(foxden-probe `Mp4Demuxer`, `Mp4Sample`: decode and presentation times through
the first edit, chunk-read PCM, ffmpeg's interleaving, seeking to a sync
sample). P11.2c is split into c1 and c2. P11.2c1 builds video sample
entries for Matroska streams (foxden-media `VideoSampleEntry`, `Vp9Config`,
`ColourCodes`, `BoxWriter`, `RemuxError`; matching ffmpeg's mov muxer)
and guesses decode times (`decode_times`). P11.2c2 builds audio sample
entries (`AudioSampleEntry`, `Ac3Config`: mp4a/esds, ac-3, ec-3, Opus,
fLaC, alac). P11.2c is done. P11.2d writes fMP4 (foxden-media `InitSegment`,
`MediaSegment`, `Fmp4Track`, `TrackFragment`), read back by ffprobe for
Matroska and MP4 clips. P11.2e cuts segment n of a `SegmentPlan`
(foxden-media `RemuxSource`, `SourceDemuxer`, `TrackTiming`): independently
made segments read back as the source and start at their playlist
times. P11.2 is done. P11.3 writes MPEG-TS segments (foxden-media
`TsPackager`, `TsWriter`, `AnnexB`, `Adts`; `RemuxSource::ts_segment`),
read back by ffprobe at their times. P11.4 is split into a-d in PLAN.md.
P11.4a adds the encoding request and job state (foxden-media
`EncodingRequest`, `EncodingJob`, `stream_copy`): stream choice, copy
decisions, output bit rates, sizes and frame rates.
P11.4b serves `GET`/`HEAD /Videos/{itemId}/master.m3u8` for remuxes
(foxden-media `hls_codec_string`, `MasterPlaylist`, `RemuxSource::serves`;
foxden-api `encoding_query`, `legacy_params`, `variant_url`,
`dynamic_hls_routes`); requests that need a transcode answer 500 until
Phase 12. P11.4c serves `main.m3u8` and the segments
(`/Videos/{itemId}/hls1/...`, fMP4 and MPEG-TS) from open remux sources
(foxden-media `HlsVariant`, `RemuxSource::open_job`; foxden-api `hls_segment`,
`HlsJobs`). P11.4d adds audio HLS (fitting audio is copied, ADR 0019
notes), `live.m3u8` (500 until Phase 12) and `HlsSegmentController`
(`foxden_api::HlsCall`, `hls_segment_routes`). P11.4 is done.
P11.5 is split into a1-e in PLAN.md. P11.5a1 adds foxden-media `subtitles`:
the track model and event filtering, Jellyfin's six writers, and libse's
SubRip loader behind the parser dispatch. P11.5a2 adds libse's ASS,
SSA and WebVTT loaders (Jellyfin's parser tests pass); character set
detection of sidecar files waits for P11.5c. P11.5b is split into b1-b3;
P11.5b1 extracts SubRip and ASS tracks natively as jellyfin-ffmpeg's
copies (`subtitle_extraction`, `SrtMuxer`, `AssMuxer`, cache paths).
P11.5b2 converts `text`, `webvtt` and `mov_text` tracks to SRT as
jellyfin-ffmpeg's `-c:s srt` does (`SrtConversion`, `SrtEncoder`,
`MovTextDecoder`, `text_decoders`).
P11.5b3 extracts those tracks into the subtitle cache when a scan probes
a new or changed file (foxden-library `ProbeHook`, foxden-media `SubtitleCache`
with a record of the file's size and time; demuxers read only selected
streams). P11.5b is done.
P11.5c is split into c1-c3 in PLAN.md. P11.5c1 serves embedded text
tracks at `Stream.{format}` (anonymous, ADR 0020 notes) and
`subtitles.m3u8` (foxden-api `subtitle_routes`, `SubtitleExtractions`;
foxden-media `SubtitleConversion`); image tracks answer 500 until P11.5d.
P11.5c2 is split into a and b. P11.5c2a reads external file names as
Jellyfin does (foxden-naming `external_path_parser`).
P11.5c2b is split into b1 and b2. P11.5c2b1 probes sidecar files natively
(foxden-probe `probe_sidecar`) and maps stream numbers to file positions
(foxden-media `file_position`) in the remux and the subtitle cache.
P11.5c2b2 stores sidecars as external streams numbered before the file's
own on scans (foxden-library `sidecar_streams`, `FileData::sidecar_files`,
migration 0025); a changed sidecar set probes the video again. P11.5c2
is done. P11.5c3 serves sidecar subtitles (character sets by chardetng,
ADR 0022; `.mks` through the cache; PGS raw); formats only ffmpeg reads
wait for Phase 12. P11.5c is done.
P11.5d extracts subtitles in the background when `PlaybackInfo` answers
(`SubtitleExtractions::prepare`) and copies PGS natively (`SupMuxer`).
P11.5e is split into e1 and e2. P11.5e1 serves the fallback fonts and the
remote subtitle routes with no provider installed.
P11.5e2 takes subtitle uploads and deletes without touching media folders
(ADR 0023; foxden-api `subtitle_edit_routes`, `ScanCoordinator::refresh_item_media`,
migration 0026). P11.5 is done.
Phase 12 (playback III) has started; P12.1 is split into a and b. P12.1a
adds the media backend chain (foxden-media `BackendChain`, `MediaBackend`:
native remux first, ffmpeg last; `FallbackPolicy` in `transcoding.toml`),
which the HLS routes choose through.
P12.1b finds and checks jellyfin-ffmpeg at startup (foxden-media
`FfmpegBinary`, a warning in `ServerWarnings` when missing) and has
PlaybackInfo mark sources no backend serves as not transcodable. P12.1 is
done. P12.2 is split into a and b. P12.2a runs ffmpeg jobs as Jellyfin's
`TranscodeManager` does (foxden-media `TranscodeManager`, `TranscodingJob`,
`ffmpeg_command`, `FfmpegProgress`: per-job logs, progress from stderr,
ping and kill timers, kills with file deletion; `AppState::transcodes`,
reached by playback reports and `DELETE /Videos/ActiveEncodings`; the
transcode folder emptied at startup). Not yet: progress in session
`TranscodingInfo` and `ValidatePlayMethod` (P14.2). P12.2b adds the
throttler and the segment cleaner (foxden-media `TranscodingThrottler`,
`SegmentCleaner`, `JobPacing`, `PacingSettings` from `encoding.toml`;
`FfmpegBinary::pause_key_supported`); the segment routes record download
positions from P12.3. P12.2 is done.
P12.3 is split into a1-a5 and b in PLAN.md. P12.3a1 builds the audio
arguments (foxden-media `AudioArguments`: encoder, bit rate or VBR, channels,
sample rate, the downmix filters of all five algorithms and the boost,
`DownMixAlgorithm` with Dave750 by default; HLS and progressive forms);
`EncodingJob` now knows HLS from progressive and applies Jellyfin's
channel limits. P12.3a2 builds the video arguments for software encodes
(foxden-media `VideoArguments`: libx264/libx265/SVT-AV1 preset, CRF and caps,
profile and level, HLS keyframes, deinterlace and scale filters;
`ResolutionLimit` lowers size ceilings to the bit rate in `EncodingJob`).
P12.3a3 builds whole command lines (foxden-media `CommandLine`,
`TranscodeSettings`: input options and seeking, inputs with external
audio, maps, threads; HLS fMP4 and MPEG-TS, progressive video and audio),
run end to end through jellyfin-ffmpeg.
P12.3a4 is split into a and b. P12.3a4a serves video and audio HLS
through ffmpeg (foxden-api `hls_transcode`: Jellyfin's output paths, start,
seek restarts, waiting for complete segments, request counts and
download positions; `EncodingSettings` reads `encoding.toml` with
Jellyfin's defaults for missing keys). P12.3a4b serves `live.m3u8` as an
ffmpeg event playlist and the legacy `HlsSegmentController` routes from
the transcode folder. P12.3a4 is done.
P12.3a5 is split into a and b. P12.3a5a serves non-static video and audio
streams as progressive ffmpeg transcodes (foxden-api `progressive_transcode`:
Jellyfin's output paths and containers, reading the growing output,
bytes downloaded, requests ended with the response). P12.3a5b answers
`/Audio/{id}/universal` transcodes (foxden-api `universal_transcode`: the HLS
audio master playlist or the progressive stream, requests built as the
controller builds them). P12.3a5 is done.
P12.3a7 is split into a and b. P12.3a7a starts software x264/x265
encodes at the slowest preset this host has kept a margin above real
time with (ADR 0025; foxden-media `EncoderSpeeds`, `AdaptivePresets`,
`FfmpegProgress::speed`; foxden-api `AppState::plan_preset`): every such
encode of a file source teaches its speed, the choice is behind
`AdaptiveEncoderPreset` in `transcoding.toml` (off until concurrent
encodes are measured), an admin's `EncoderPreset` wins.
P12.3a7b changes the preset of HLS VOD x264 encodes during playback, one
step at the segment being written (foxden-media `PlaybackSteps`; foxden-api
`hls_transcode::preset_step`), behind `AdaptivePresetDuringPlayback`
(off); such encodes pin x264's reference frames to 1 so the stream's
parameter sets stay the client's. P12.3a7 is done.
P12.3b is split into b1 and b2. P12.3b1 checks the video-copy, audio
transcode path end to end through ffmpeg (HLS MPEG-TS and fMP4, HEVC as
`hvc1`, progressive streams).
P12.3b2 handles dynamic HDR metadata on copies (foxden-media
`HdrMetadataRemoval`, `BitstreamOptions` probed from ffmpeg): copies that
must drop Dolby Vision or HDR10+ metadata go to ffmpeg with the removal
filters, and Dolby Vision clients get `dvh1`/`dav1` tags. P12.3b is done.
P12.4 is split into a and b. P12.4a tone maps HDR sources in software
encodes with jellyfin-ffmpeg's `tonemapx` (the `Tonemapping*` encoding
options; `FfmpegBinary::tonemapx_supported`).
P12.4b is split into b1 and b2. P12.4b1 burns picture subtitles (PGS,
DVD, from the file or a sidecar) into software encodes with an `overlay`
filter graph.
P12.4b2 burns text subtitles in with `subtitles=` (the cached track or the
sidecar with its character set; the file's font attachments extracted
natively, foxden-api `burn_in_files`). P12.4 is done; Phase 12 is done (M4
check-in with the user pending).
Phase 7 (library scanning) is in progress: P7.0 gives foxden-db a scan
write path: batch saves (`ItemRepository::save_many`) and ancestor writes
(`save_ancestors`, subtree moves in `set_ancestors`) that rewrite only
changed rows, so an unchanged rescan writes nothing.
P7.1a stores libraries as rows (ADR 0014): foxden-core `Library`,
`LibraryType`, `LibraryOptions` (Jellyfin's defaults), `LibraryRepository`.
P7.1b adds the foxden-library `VirtualFolders` service and the 8
`/Library/VirtualFolders` endpoints (`refreshLibrary` waits for P7.6;
removing a library does not yet remove its items).
P7.2a ports the resolver ignore rules (`foxden_library::ignore`).
P7.2b walks media folders into a `FolderTree` (`foxden_library::walk`).
P7.3 resolves movies in a walked movies library (`resolve::resolve_movies`).
P7.4 resolves series, seasons and episodes (`resolve::resolve_series`).
P7.5 resolves artist and album folders and tracks (`resolve::resolve_music`).
P7.6 (scanner) is split into a-e in PLAN.md; P7.6a adds sort names and
user data / presentation keys (foxden-core `sort_name`, `item_keys`).
P7.6b builds a library's items from its walked folders
(`build::library_items`, `ScannedItem`, `assign_keys`).
P7.6c1 stores provider ids, genres/studios/tags/artists and people with
items (foxden-core `ItemValues`, `ItemPerson`, `person_id`; foxden-db `item_lists`).
P7.6c2 reads and merges NFOs on a scan (`build::apply_local_metadata`,
`metadata::item_metadata`/`set_item_metadata`).
P7.6c3 probes new or changed media files and applies embedded track tags
(`build::probe_media`).
P7.6d runs a whole library scan (`scan::scan_library`, `ScanReport`,
`remove_deleted_libraries`); an unchanged rescan writes no rows.
P7.6e benchmarks a 5000-item scan (`docs/performance.md`).
P7.7a runs scans through `ScanCoordinator` (every 12 hours, on request,
`POST /Library/Refresh`, `refreshLibrary`, refresh state in
`VirtualFolderInfo`).
P7.7b watches monitored libraries' media folders and requests rescans
(`scan::run_library_monitor`). Phase 7 is done.
Phase 6 (local metadata, foxden-library `metadata`) is done: NFO readers for
every item kind (P6.1–P6.4a), embedded audio tags read the way ATL does
on foxden-probe's own tag readers (P6.4b, ADR 0013) and mapped like
`AudioFileProber`, local artwork discovery (P6.5), and the merge rules
(P6.6: `metadata::merge`, `apply_local_metadata`, `apply_audio_tags`;
the NFO's season number beats the path's, PLAN section 1). Known gaps:
WAV tags, APE tags outside MP3, LRC A2 beats, no Lidarr or `season.nfo`
fixtures yet.
Phase 5 (native probe, `foxden-probe`) is done. MP4, Matroska/WebM, WAV,
FLAC, MP3/MP2 and Ogg are read natively; AVI, MPEG-TS and ASF fall back to
ffprobe (ADR 0009). Codec headers match jellyfin-ffmpeg 7.1.4's ffprobe
on the fixtures in `testdata/media`. Known gaps: MP4 `r_frame_rate` for
irregular sample durations, Matroska mastering/content-light side data,
implicit HE-AAC, the HDR10+ flag; DTS with core extensions or an
extension substream falls back to ffprobe. P5.5 maps a probe result to
the domain `MediaInfo`/`MediaStream` (foxden-core).
Phase 4 is done; ADR 0010 (remote channels via rustpiped) is accepted
for P20.9. ADR 0012: wire shape stays exact, values parsed from user data
may be corrected.
Adaptive encoder presets (starting preset and changes during playback)
are on by default, at the user's request.
P12.3a6a adds segment-parallel worker groups in foxden-media
(`segment_workers`, `CommandLine::hls_chunk`); nothing uses them yet.
P12.3a6b runs HLS VOD video encodes as segment-parallel groups when the
host has room (on by default: one worker per 8 physical cores, at most
4; small hosts keep one ffmpeg; `SegmentParallelCoresPerWorker` and
`SegmentParallelMaxWorkers` change both). Phase 12 is done.

P13.1a adds metadata refreshes: `RefreshOptions` and `RefreshScope`
run as library scans that force NFO reads, replace-all merges with locks
kept, and reprobes for embedded pictures; `ScanCoordinator::
request_refresh` queues them (no endpoint yet).
P13.1b runs local metadata through `LocalMetadataProvider`s in the
library's `LocalMetadataReaderOrder` (only `NfoProvider`, registered in
foxden-providers `MetadataProviders`).

P13.2a serves `POST /Items/{itemId}/Refresh`, which queues the refresh
for the next scan.

P13.2b saves metadata editor edits (`POST /Items/{itemId}`) to the
database, with Jellyfin's cascades to children.

P13.2c serves the metadata editor's options and the per-folder content
type override (stored and shown; scans apply overrides in P13.5).

P13.3 serves the Identify and remote image endpoints: searches and
image lists are empty (no remote provider), applying a result sets
provider ids and queues a replacing refresh, downloads by URL are
stored as uploaded images.

P13.4 adds `/foxden/Library/Unmatched`, the dashboard's list of movies and
series no provider id identifies.

P13.5 makes scans resolve folders with a content type override as that
type. Phase 13 is done.

After the milestone: item refreshes scan only the library holding the
item; a scan runs its libraries side by side within one shared I/O
budget (`IoPermits`); a style and modularity audit (STYLE.md's review
rules across every crate, oversized modules split).

P14.1a serves the WebSocket: keep-alive and the session bound to it.

P14.1b1 sends live session lists over the socket (`SessionsStart`).
P14.1b2 sends `UserDataChanged` and `LibraryChanged` as changes settle
(docs/wire-format.md); library removal and collection/playlist edits
are not announced yet.

P14.1b3 sends library scan progress to administrators and the
restart/shutdown notice before closing the sockets; P14.1 is done.

P14.2a1 shows playback reports on the session (now playing, play
state, queue) and sends them to session list subscribers.

P14.2a2 moves playing sessions on between reports, stops idle
playback and serves `/Sessions/Viewing`.

P14.2a3a sends remote control commands (playstate, general, system,
message) to a session's socket and stops sessions paused too long.

P14.2a3b sends remote `Play` commands with Jellyfin's item expansion;
P14.2a (session reporting and remote control) is done.

P14.2b lets a user drop a series or video from Continue Watching and
Next Up until they play it again (ADR 0026; the foxden-web menu entry comes
with P15.11).

P14.2c counts a video stopped in its end credits (an ending chapter)
as played (ADR 0027); P14.2 is done.

P14.3a runs scheduled tasks as Jellyfin does (`/ScheduledTasks`,
triggers, Jellyfin's task ids); "Scan Media Library" is the first.

P14.3b1 sends task lists and task ends over the WebSocket.

P14.3b2 stores and serves the activity log and cues its WebSocket
subscribers.

P14.3b3 writes Jellyfin's activity entries (sessions, logins, playback,
failed tasks, users).

P14.3c1 adds the maintenance tasks; library scans log their timing.

P14.3c2 draws `<data>/splashscreen.png` after each full scan (hidden
task, foxden-images `SplashscreenBuilder`).

P14.3c3 archives old logs in one zstd file instead of deleting them, at
the user's request (ADR 0028, switch `LogArchive`); P14.3 is done.

P14.4 is split into a-d in PLAN.md. P14.4a serves `/System/Configuration`
and the named configurations (`foxden_api::configuration_routes`,
`named_configuration`: Jellyfin's defaults, bodies read over them, the
save checks). P14.4b serves the Environment routes (the folder browser,
`foxden_api::environment_routes`). P14.4c serves the plugin configuration
pages (none), client log uploads, `DisplayContent` and the
forgot-password PIN (`foxden_api::password_reset`, throttled).

P14.4d is split into d1 and d2 (ADR 0029). P14.4d1 creates, lists and
reads backups (`foxden_api::backup_archive`, `backup_routes`; foxden-db
`TableExport`). P14.4d2 restores a backup at the next start
(`foxden_api::backup_restore`, foxden-db `TableImport`). P14.4 is done; Phase 14
is done (M check-in with the user pending).

Each crate's integration tests are one test program
(`tests/integration/`), which cut the debug build output from about 45 GB
to under 10 GB.

P14.5 drops Live TV and plugin channels at the user's request (ADR 0030):
their routes answer as an unconfigured Jellyfin.

Phase 15 is planned (server skip segments first, then the web client;
PLAN.md). P15.1 serves media segments read from chapter names (ADR 0031,
extension `ChapterSegments`). P15.2 adds intros and credits found by
comparing the audio of a season's episodes (chromaprint fingerprints,
keyframe-snapped, stored under "Audio Fingerprint"), run by Jellyfin's
"Media Segment Scan" task and after full scans; chapter names win per
type (extension `AudioSegments`). The server side of skip segments is
done; the web client offers the skip in P15.9.

P15.3a sets the web client's layout (ADR 0032): `foxden-web` is one crate with
`ssr` pages (an axum router foxden-server nests under `/foxden/web/` for now) and
`hydrate` islands (`cargo xtask web-build`). Pages call the API router in
process with the browser's token from an `HttpOnly` cookie; the sign-in
page, the libraries and a poster grid island work in Chrome. P15.3b adds
the item page with a video player island (direct stream, resume, playback
reports) and measures the prototype (ADR 0032): first paint 0.22–0.32 s on
a throttled mobile link, islands live after 0.8 s, under a millisecond for
the in-process API calls. P15.4a moves the client to `/web/` in
jellyfin-web's place, following the server's `BaseUrl`; jellyfin-web's
old addresses lead to our pages. P15.4b gives it its theme and app
shell (top bar, library drawer, user menu; no script needed). P15.4c
translates the pages with jellyfin-web's strings in the browser's
language. P15.4d swaps pages in place (a playing video moves to a corner
dock and keeps playing) and adds a service worker for offline pages and
cached images (ADR 0033). The app shell (P15.4) is done. P15.5 adds the
islands' API client, sign-in that returns to the page asked for, and
Quick Connect, all without script on the sign-in pages. P15.6a fills
the home page: My Media, Continue Watching, Next Up and each library's
latest items. P15.6b sizes card images per screen (`srcset`) and colours
each card from its blurhash until the image arrives. P15.6c compresses
text, JSON and WebAssembly (zstd, Brotli, gzip) and lets pages answer 304
when unchanged. P15.6d refreshes the home page in place when the user's
data changes on any device. The home screen (P15.6) is done. P15.7a gives
library pages tabs, sorting, status filters, first-letter links and
pages of 100. P15.7b adds genre browsing for movies, shows and albums,
and album artists for music.

P15.8a adds movie and video details pages (foxden-web `item_hero`,
`item_actions`, `item_details`, `person_card`, `item_sections`; played
and favourite marks as POST forms, `user_data_change`) and the server's
similar items routes (`foxden_api::similar_items_routes`).
P15.8b adds series, season and episode pages (next up, seasons with
their years, episode lists with played toggles, more from this season,
the episodes' directors and writers on series and season pages).
P15.8c adds album, artist and track pages (track lists by disc, more
from the artist, appears on, similar albums and artists).
P15.8d adds person, genre, studio and collection pages (their items by
type; a person's birth, death and birthplace).
P15.8e gives albums, artist folders, seasons, series, collections and
playlists values from their children (years, run times, genres,
studios, ratings, album artists), as Jellyfin's metadata services do.
P15.8 is done.
P15.9 is split into a-f (ADR 0034). P15.9a: the player island asks
`PlaybackInfo` with a device profile built from the browser's support
and plays the file or the HLS transcode (natively), reporting what it
plays.
P15.9b adds our MSE loader, which plays the server's fMP4 HLS where the
browser has no native HLS.
P15.9c gives the started player a theatre view over the shell with our
own controls (seek bar with buffered ranges and chapters, time, volume,
speed, fullscreen, keyboard; audio and subtitle menus that re-ask
`PlaybackInfo` and resume at the position) and "Resume" / "Play from
beginning" on the page. WASM 388 KB (167 KB gzip); the size pass is in
ADR 0034's notes.
P15.9d draws WebVTT subtitles in a layer of ours (size, offset, above
the controls), holds the first frame until they load, and leaves ASS/SSA
and image subtitles burned in by the server (ADR 0034). The server's
master playlist now names the video codec of transcodes.
P15.9e adds skip segments to the player (a "Skip Intro" button, or
skipping by itself, per type as jellyfin-web keeps the choice) and "Up
next" for episodes, which plays the next episode at the end.
P15.9f hands playback to the desktop apps' mpv when the page runs inside
one (detected by their injected shell; tested by emulation only, ADR
0034). P15.9 is done.
P15.10 is split into a-e (ADR 0035). P15.10a: the music player island
lives in the shell (kept across page swaps, restored after a reload from
the queue in local storage) with a mini player bar; albums, artists,
tracks and track rows play through it.
P15.10b adds the Now Playing view with the queue (reorder, remove, jump),
history, shuffle and repeat, "Play next" / "Add to play queue" menus, and
"Play" on playlists.
P15.10c groups an artist's albums (albums, singles and EPs,
compilations, appears on), adds their top tracks, and a sortable songs
table as the music library's Songs tab.
P15.10d plays gaplessly (the next track preloaded on a second element),
with optional crossfade, extends a finished queue with an Instant Mix,
and drives the system's media controls.
P15.10e plays music through the desktop apps' mpv (tested by emulation).
PLAN adds P15.10f (wasm-split, approved) and P15.9g (our own ASS
renderer on Canvas 2D, the user's choice over JASSUB).
P15.10f makes both players lazy islands: `cargo xtask web-build` splits
their code into chunks with wasm-split-cli, so a page without a player
loads a 162 KB module (69 KB gzip) instead of 587 KB.
P15.9g draws ASS/SSA with our own renderer (ADR 0036): Rust parsing and
layout, Canvas 2D drawing, the video's fonts through FontFace, a lazy
chunk of 59 KB; the server's attachments endpoint serves the fonts, and
burn-in remains the fallback. P15.9h adds `\t` transforms, rotation
and shear about `\org`, karaoke, rectangle clips and collisions
between events; vector drawings and `\frx`/`\fry` perspective remain
gaps (ADR 0036).

P15.11 is split into a-c. P15.11a gives the home page's Continue
Watching and Next Up cards a menu: "Mark played" and "Stop tracking this
series" (or "Remove from Continue Watching"), posted in place.

P15.11b adds the home screen settings page: sections chosen and
ordered by dragging, stored as jellyfin-web stores them, and an optional
merged Continue Watching and Next Up row (ADR 0037).

P15.11c adds keyboard shortcuts: jellyfin-web's video player keys and
a few of ours, a list of them on `?` (and in the user menu), and the
home-page key (ADR 0034 notes).

P15.12 is split into a-f. P15.12a adds the search page: results grouped
as jellyfin-web groups them, following typing, opened from the top bar
or with `/` and `s`.

P15.12b adds the favourites page (drawer entry), grouped as
jellyfin-web's Favorites tab.

P15.12c is split into c1 and c2. P15.12c1 adds the playback and
subtitle settings pages (user menu "Settings", tabs beside the home
screen's), stored as jellyfin-web stores them; the player skips by the
chosen lengths and follows the next-episode and "Up next" choices.
P15.12c2 adds the settings jellyfin-web keeps in the browser (streaming
limits, subtitle burn-in, our text size) and the display page's
language, through the `LocalSettings` lazy island; the players follow
them.

P15.12d lets library grids' cards be selected (a long press or the
"Select" button) and marked played or unplayed together (`MultiSelect`
lazy island, `/web/items/played`).

P15.12e adds the sleep timer (ADR 0038): the player's menu stops
playback after this or the next few episodes, counted per tab.

P15.12f adds spoiler protection (ADR 0039, Display settings): unstarted
episodes' own pictures come blurred from the server and their
descriptions fold away. P15.12 is done.

P15.13 is split into a-j in PLAN.md. P15.13a adds the dashboard for
administrators (`/web/dashboard`, a drawer entry): the server card with
Scan All Libraries, Restart and Shutdown (asked first), running tasks,
devices, activity, alerts and paths; and the About page and block
(`/foxden/System/About`: versions, licence, the JPEG XL backend, ADR 0008).
P15.13b adds the General and Networking settings pages (`config_form`:
forms over the server's configuration JSON, unknown fields kept).
P15.13c adds the users list (delete behind a confirmation) and the
add-user page with library access.
P15.13d adds one user's pages (`/web/dashboard/users/{id}/...`: profile,
access, parental control, password); the policy is edited as JSON
(`config_form`, `access_list`).
P15.13e adds the libraries pages: list (scan, rename, remove), add and
manage (folders through a script-free folder browser, the options our
scans honour), and the default metadata language and country.
P15.13f adds the startup wizard (`/web/wizard/...`), where the sign-in
page sends the browser until the server is set up.
P15.13g adds the Transcoding, Resume and Streaming settings pages.
P15.13h adds the scheduled tasks (start, stop, triggers) and the
activity log pages.
P15.13i adds the logs (slow response settings, files, one file's text),
devices (rename, delete, delete all) and API keys (create, revoke) pages.
P15.13j adds the backups page (create with metadata and subtitles,
restore asked first). P15.13 is done; M5 checked in with the user
(2026-12-08).

Phase 17 (native audio, subtitles, conformance harness) has started;
P17.1 is split into a-c in PLAN.md (ADR 0040). P17.1a adds the L1 crate
`foxden-audio`: codec ids (`AudioCodec`, ffprobe's names), `AudioSpec`,
`PcmBuffer` (interleaved f32 on ffmpeg's scale), the `AudioDecoder` and
`AudioEncoder` traits, and `signal_compare` (lag, SNR per channel,
bit-exactness). P17.1b adds the decoder harness (foxden-media
`ConformanceCase`: each audio stream of a Matroska or MP4 clip, decoded
natively and compared with jellyfin-ffmpeg's float WAV decode against
`foxden_audio::DecoderFloor`), `foxden_audio::open_decoder` and a native PCM
decoder, bit-exact on the fixtures. P17.1c is split into c1 and c2.
P17.1c1 adds the encoder harness (foxden-media `EncoderCase`, `ElementaryFile`:
foxden-audio's `test_signal` through a native encoder, written as WAV, ADTS,
FLAC or a raw self-framed stream, decoded by jellyfin-ffmpeg; lossless
bit-exact, lossy within `SNR_MARGIN_DB` of jellyfin-ffmpeg's encoder at
the same bit rate) and a native PCM encoder. P17.1c2 adds
`cargo xtask codec-status`, which writes `docs/codec-status.md` (every
case, a summary per codec family), and `foxden_audio::is_enabled`, whose
families must pass there (PCM decode and encode so far). P17.1 is done.
P17.2 is split into a-d in PLAN.md. P17.2a adds `testdata/codecs/`
(harness clips from `scripts/gen-codec-vectors.sh`, scanned with
`testdata/media`) and `foxden_audio::SymphoniaDecoder` (symphonia 0.6),
enabled for MP3 (about 120 dB against jellyfin-ffmpeg) and MP2 (81 to
85 dB). P17.2b adds FLAC and ALAC through the wrapper (bit-exact,
enabled) and Vorbis (stereo 138 dB, but symphonia's 5.1 decode is wrong,
so Vorbis is not enabled; docs/pitfalls.md). P17.2c adds AAC-LC mono
and stereo through symphonia (125 to 139 dB, enabled); other AAC streams
(5.1, HE-AAC) are declined and stay on ffmpeg. P17.2d adds Opus through
`opus-pure` (`foxden_audio::NativeOpusDecoder`, 80 to 88 dB against
jellyfin-ffmpeg's libopus decoder, the reference for Opus per ADR 0040's
notes; enabled). P17.2 is done.
P17.3 is split into a and b. P17.3a adds AC-3 and E-AC-3 through
`oxideav-ac3` (`foxden_audio::OxideavDecoder`; floor 30 dB for the decoders'
own dither, ADR 0040 notes; enabled). P17.3b adds the DTS core through
`oxideav-dts` (97 to 121 dB, enabled; DTS-HD decodes as its core). P17.3
is done. P17.4 is split into a and b. P17.4a adds the FLAC encoder
(`foxden_audio::FlacEncoder` over `flacenc`, 16 or 24 bits; round trips
bit-exact, enabled); `EncoderConfig` gains `bits_per_sample`. P17.4b adds
the Opus encoder for mono and stereo (`foxden_audio::NativeOpusEncoder` over
`opus-pure`, libopus's default settings; within 1 dB of jellyfin-ffmpeg's
libopus, enabled; surround declined) and Ogg files for the harness
(`foxden_audio::write_ogg_opus`). P17.4 is done. P17.5 wires the AAC-LC
encoder (`foxden_audio::NativeAacEncoder` over `oxideav-aac`) but leaves it
off: about 2 dB below jellyfin-ffmpeg's encoder (docs/pitfalls.md), so
AAC encoding stays on ffmpeg.
Phase 16 (GPU pipeline) has started, on the user's laptop (ADR 0041).
P16.1 adds the L1 crate `foxden-gpu` over `vulkanalia`: `foxden_gpu::probe`
chooses the device with a video decode queue, reads every profile's
limits (`GpuCapabilities`, `CodecCapability`) and `VideoDevice::open`
creates a logical device on its decode and encode families; feature
`vulkan` (foxden-server default). foxden-media's chain is native remux →
`GpuBackend` → ffmpeg; the GPU backend's reasons name what the startup
probe (`AppState::probe_gpu`) found.
P16.2 adds the L1 FFI crate `foxden-placebo-sys` (ADR 0042): bindgen at
build time over the system libplacebo (7.349 or newer, found with
pkg-config), C enums as newtypes, and owning wrappers `PlaceboLog`
(into `tracing`), `PlaceboVulkan` (a libplacebo-made device for now)
and `Renderer`; P16.4 replaced the last two with `PlaceboGpu`.
P16.3 is split into a and b in PLAN.md. P16.3a adds `foxden_gpu::h264`
(ADR 0043): `H264Stream` over cros-codecs' parser and DPB yields
`Decode` and `Output` events (slices, order counts, references with DPB
slots), checked on the CPU against jellyfin-ffmpeg's output order for
the fixtures in `testdata/video` (`scripts/gen-video-fixtures.sh`).
P16.3b decodes them on the GPU (ADR 0044): `foxden_gpu::H264Decoder` (video
session and parameters, NV12 DPB and output images, bitstream buffer)
follows `H264Stream`'s events and reads frames back (`Nv12Frame`) on a
new general queue of `VideoDevice`; every fixture decodes bit for bit
like jellyfin-ffmpeg. Each call still waits for the GPU. P16.3 is done.
P16.4 adds the libplacebo stage (ADR 0045): `foxden_gpu::PlaceboStage`
imports `VideoDevice` into libplacebo (shared queue lock, libplacebo's
features enabled), wraps decoded NV12 images and renders them, scaled
and colour converted (`VideoColour`, H.273 code points), into a
`ScaledFrame` (an NV12 image read back as `Nv12Frame`). Synchronous,
like the decoder.
P16.5 is split into a and b in PLAN.md. P16.5a adds H.264 encode
(ADR 0046): `foxden_gpu::H264Encoder` (High profile, IDR and P pictures,
CBR/VBR/constant QP, SPS cropping and VUI, `EncodeSettings` with
the level from table A-1) encodes `ScaledFrame`s made for it
(`PlaceboStage::new_encoder_frame`) into Annex B `EncodedFrame`s.
P16.5b is split into b1 and b2 in PLAN.md. P16.5b1 adds the segment
producer (ADR 0047): `foxden_media::gpu_transcode::GpuTranscode` makes one
fMP4 or MPEG-TS segment per call, H.264 video decoded from the keyframe
before it, scaled and encoded from an IDR picture, audio copied as the
remuxer does; `GpuTranscode::check` says which jobs it takes and
`gpu_encode_settings` maps a job to the encode. foxden-media's `gpu`
feature (on through foxden-api `gpu` and foxden-server `vulkan`) builds it.
P16.5b2 serves them (milestone M6 reached): `GpuBackend` accepts HLS
jobs `GpuTranscode::check` takes when the device decodes and encodes
their sizes, foxden-api keeps the playback's `GpuTranscode` in `HlsJobs`
(`SegmentSource`) and makes segments on blocking threads with one
lazily opened, shared device (`foxden_media::shared_gpu::SharedGpu`).
P16.6 is split into a, b and c in PLAN.md. P16.6a adds the HEVC stream
state (ADR 0048): `foxden_gpu::hevc::HevcStream` (picture order counts,
reference picture sets, DPB and output order over cros-codecs' parser;
RASL pictures of the starting IRAP picture skipped; 4:2:0 at 8 or 10
bits). `DpbSlot` and `PictureId` moved to the crate root, re-exported
by both codec modules.
P16.6b decodes HEVC on the GPU (ADR 0049): `foxden_gpu::HevcDecoder`, Main
to NV12 and Main 10 to P010, read back as `DecodedFrame`
(`Nv12Frame`/`P010Frame`); the codec-independent half of both decoders
is `vulkan::decode_session::DecodeSession`. Every HEVC fixture decodes
bit-exact against jellyfin-ffmpeg.
P16.6c is split into c1 and c2. P16.6c1: `PlaceboStage::render` takes a
`DecodedImage` (`H264Decoder::output_image`, `HevcDecoder::output_image`)
and renders P010 pictures too (ADR 0045).
P16.6c2 serves HEVC sources on the GPU (ADR 0047): `GpuTranscode` takes
8- and 10-bit SDR HEVC (`SourceStream`/`SourceDecoder` wrap both
codecs); HDR stays with ffmpeg. Decode cuts keep the pictures the ending
keyframe leads (open GOPs). P16.6 is done.
P16.7 is split into a, b and c in PLAN.md. P16.7a: the stage tone maps
HDR sources (ADR 0050): `HevcStream` reads HDR10 static metadata from SEI
messages (`HevcPicture.hdr`), `PlaceboStage::render` takes a
`PictureColour`, `set_tone_mapping` picks a `ToneMapAlgorithm` (BT.2390
by default, no peak detection). Pictures follow the linked libplacebo,
not jellyfin-ffmpeg's bundled one (7.387's film response looks
different).
P16.7b: GPU transcodes take PQ and HLG HEVC sources and tone map them to
BT.709 with the configured `TonemappingAlgorithm` (`GpuEncode`: source
colours for the stage, BT.709 for the encode; foxden-api passes the
`Tonemapping*` options).
P16.7c: Dolby Vision with a compatible base layer (profiles 7 and 8) is
transcoded on the GPU from that layer, as Jellyfin does; profile 5 stays
with ffmpeg. `HevcStream` skips the unspecified NAL types (RPUs).
P16.7 is done.
P16.8 is split into a-d in PLAN.md. P16.8a adds the AV1 stream state
(ADR 0051): `foxden_gpu::av1::Av1Stream` over cros-codecs' parser (low
overhead OBUs, nine DPB slots for the eight reference slots, hidden
frames shown by `show_existing_frame`, tile offsets; Main profile at 8
or 10 bits). AV1 fixtures (SVT-AV1) are in testdata/video.
P16.8b decodes AV1 on the GPU (ADR 0052): `foxden_gpu::Av1Decoder`, Main
to NV12 and Main 10 to P010, without film grain (the stage applies it
in P16.8d); every AV1 fixture decodes bit-exact against libdav1d.
Declined: frame ids, superres, frame size changes.
P16.8c decodes VP9 on the GPU (ADR 0053): `foxden_gpu::vp9::Vp9Stream`
over our own uncompressed header parser and superframe split, and
`foxden_gpu::Vp9Decoder` (profile 0 to NV12, profile 2 to P010). Every 8-bit
VP9 fixture decodes bit-exact. RADV decodes 10-bit VP9 inter frames
wrong, so `vulkan::driver_quirks` keeps profile 2 off the GPU there.

P16.8d1 transcodes AV1 and VP9 sources on the GPU path (foxden-media:
`SourceStream`/`SourceDecoder` variants, the backend chain checks AV1
Main/Main 10 and VP9 profile 0/2 decode); AV1 HDR10 metadata OBUs feed
tone mapping. P16.8d2 adds AV1 film grain in the libplacebo stage (ADR
0054): `foxden_gpu::FilmGrain` rides on each AV1 output event and
`PlaceboStage::render` hands it to libplacebo.

P16.9 a-b encode HEVC on the GPU (ADR 0055): `foxden_gpu::HevcEncoder` (Main,
IDR and P pictures) on `vulkan::EncodeSession`, shared with the H.264
encoder; foxden-media's GPU path writes HEVC (fMP4 `hvc1`/`hvcC`, MPEG-TS)
when the job's output codec is `hevc`, through `gpu_encoder::GpuEncoder`.

P16.9c encodes AV1 on the GPU (ADR 0056): `foxden_gpu::Av1Encoder` (Main,
key and inter frames, one reference) for picture sizes in whole blocks
of the device's alignment; foxden-media's GPU path writes it to fMP4
(`av01`/`av1C`) when the job's output codec is `av1`, the backend
declining sizes the device would pad (1080p on RADV).

The GPU path burns embedded PGS and VobSub subtitles in (P16.10a-d,
ADR 0057): native decoders (`subtitles::pgs_decoder`,
`subtitles::vobsub_decoder`), `SubtitleTimeline` with ffmpeg's
`sub2video` timing, Jellyfin's canvas scaling (`SubtitleScaling`), and
libplacebo overlays in the stage (`PlaceboStage::upload_overlay`,
`Overlay`). Text subtitles are burnt in on the GPU path too (P16.10e):
the file `burn_in_files::prepare` finds, through `BurnInScript` into
`foxden_ass::AssRasterizer` (`burnt_subtitles`), the media's attachments as
fonts. Sidecar picture files, DVB subtitles, text formats `BurnInScript`
does not read (SAMI, ...) and hosts without fonts stay with ffmpeg.
The Vulkan H.264 encode on RADV damages the first macroblock of some P
pictures, deterministically, depending on content and QP (H.264 only;
docs/pitfalls.md): P16.9d, reduced to a four-frame raw-input case for a
Mesa report, which the user has filed.
The ASS model (script, override tags, layout, `AssTrack`) is in the L1
crate `foxden-ass`, shared by the web client and burn-in; its `raster`
feature draws tracks into RGBA bitmaps close to libass (ADR 0058:
cosmic-text + tiny-skia, fonts through fontconfig's alias rules).
`BurnInScript` (foxden-media) turns SubRip, WebVTT and ASS files into the
ASS script ffmpeg's `subtitles=` filter gives libass, matching
jellyfin-ffmpeg exactly on the fixtures.

## Next
Phase 18 (importer) is split into P18.1-P18.6 in PLAN.md (ADR 0059:
import an already-migrated Jellyfin 10.11 program data folder into an
empty database, keeping Jellyfin's ids). P18.1 adds the fixture
(`testdata/jellyfin-10.11/`, made by the official 10.11.11 container,
`scripts/gen-jellyfin-fixture.py`), the `foxden-import` crate's
`JellyfinSource` (private database copy, migration check, `PathMap`) and
`foxden import ... --dry-run`. P18.2 imports the configuration
XML into our TOML files (`foxden_api::JellyfinConfiguration`, through
`foxden_library::metadata::from_xml`) and the libraries with Jellyfin's ids
(`foxden_import::JellyfinLibraries`); the command runs them from P18.6.
P18.3 adds `foxden_import::JellyfinImport` (rows written through
`foxden_db::BulkInsert` in one transaction): users, policy, profile images,
sessions, API keys, display preferences, activity log. P18.4a imports
the items, reshaped to the tree a scan here builds. P18.4b adds streams,
chapters, attachments, keyframes, segments, trickplay infos and the file
facts a scan compares. P18.4c imports item images (metadata
folder pictures copied). P18.5 imports user data, playlists and
collections. `foxden import` runs the whole import (database, then
configuration files; guide in docs/importing.md). An imported fixture answers its users as
Jellyfin did, and a scan afterwards changes nothing (moved media takes
new ids). The playlists view is Jellyfin's per-user `UserView`
(`GetNamedView`), made on request. Phase 18 is done; next is Phase 19
(post-MVP features; no remote metadata providers, ADR 0060; plugins as
separate processes, ADR 0061). Phase 19 started with P19.1, trickplay
and chapter images: P19.1a stores and serves trickplay sets (endpoints,
DTO field, master playlist lines, importer copies Jellyfin's sheets).
P19.1b samples one picture per interval from keyframes (ADR 0062: GPU
first, ffmpeg otherwise; tile sheets in memory), about 50 times less
CPU time than Jellyfin's ffmpeg command.
P19.1c1 generates sets: the "Generate Trickplay Images" task, and
videos queued by scans and refreshes in libraries that extract during
scans (never blocking the scan). P19.1c2 keeps them up: a file whose
write time changes loses its sets (made again by the queue), a removed
item its folder, and "Migrate Trickplay Image Location" moves sets
where `SaveTrickplayWithMedia` says.
P19.1d1 stores chapter pictures (kept across re-probes) and serves
them (DTO fields, `/Items/{id}/Images/Chapter/{index}`).
P19.1d2 takes them from keyframes in one pass per video (GPU first,
ffmpeg otherwise): the "Extract Chapter Images" task and the picture
queue fed by scans.
P19.1d3 adds dummy chapters and Jellyfin's chapter names to probes,
and the importer copies Jellyfin's chapter pictures. P19.1 (trickplay
and chapter images) is done.
P19.2 (plugins as separate processes, ADR 0061) is planned as a-g in
PLAN.md. P19.2a publishes server events (`foxden_api::EventHub`,
`ServerEvent`): items, playback, user data, users, sign-ins, sessions
and tasks, numbered, with a ring of recent ones for resuming.
P19.2b streams them at `/foxden/Events` (a WebSocket for administrators:
type filter, resume by run instance and number; `docs/plugins.md`).
P19.2c1 posts them to webhooks (`/foxden/Webhooks`; foxden-db `webhooks`,
foxden-api `WebhookDelivery`: a queue and task per webhook, HMAC-SHA256
signatures, retries).
P19.2c2 added the dashboard's Webhooks page; P19.2d plugin
registration (`/foxden/Plugins`, a settings schema) behind Jellyfin's
`/Plugins` endpoints; P19.2e `/Packages` and `/Repositories` from the
registrations (nothing installs); P19.2f generated settings pages
for jellyfin-web (`/web/ConfigurationPage`) and our dashboard's
Plugins pages.
P19.2g adds the example plugin `examples/notifier`, run by an
integration test; P19.2 is complete.
Database tests use `#[foxden_test_database::test]` (a migrated template
copied per test). ADR 0063 decides external sign-in: LDAP first, then
OIDC; identities linked by permanent id, existing accounts linked by an
administrator, optional accounts on first sign-in, Quick Connect for
apps without a browser.
P19.3a adds sign-in providers (`/foxden/AuthProviders`, settings checked
in foxden-core `SignInSettings`, write-only secrets) and the identity table;
`/Auth/Providers` lists enabled ones (`docs/sign-in.md`).
P19.3b signs users in through LDAP (`ldap3`, rustls): users given an
LDAP provider are linked to their directory entry at the first sign-in;
a name with no local user signs in its linked user; tests run against an
in-process directory (`foxden-test-ldap`, on `ldap3_proto`).
P19.3c makes accounts at a first LDAP sign-in (`CreateUsers`) and
follows `AdminGroup` at each sign-in.
P19.3d lets an administrator link and unlink a user's identity
(`/foxden/Users/{userId}/Identities`, a directory name looked up) and
refuses password changes and resets for users whose provider keeps
their password.
P19.3e adds the dashboard's sign-in provider pages (add, edit, test)
and a user's Sign-in tab (link, unlink).
P19.3f adds the OpenID Connect core in foxden-auth (`OidcClient`: discovery,
code flow with PKCE, ID token checks with ring, userinfo; people matched
by `sub`), tested against an in-process provider (`foxden-test-oidc`).
P19.3g adds `/foxden/SignIn` (providers, start, finish) and the web
client's "Sign in with ..." buttons and callback; no jellyfin-web
credentials page (another origin, ADR 0063 amended).
P19.3g2 lets a signed-in user link and unlink their own OIDC identity
(`/foxden/SignIn/Oidc/{providerId}/Link`, `/foxden/SignIn/Identities`, the
web client's Settings, Sign-in tab), keeping their password, and tests
OIDC providers from the dashboard (discovery and keys fetched afresh).
P19.3h adds the setup guides (docs/sign-in.md, "Setting up": OpenLDAP,
Active Directory, LLDAP; Authentik, Keycloak, Authelia) and the web
client's Settings, Quick Connect page, where a signed-in user approves
another app's code (the way into apps for OIDC-only people). P19.3 is
done.
P20.1 is done: docs/reverse-proxy.md (nginx over the Unix socket, with
HTTP/3, TLS, Brotli, workers and system settings; nginx over TCP) and
docs/postgresql.md (PostgreSQL 19 on the host or in a container,
tuning, backups, upgrades). Traefik was dropped (user decision). The
API reads request bodies up to Kestrel's 30 000 000 bytes, and
`/health` answers `Unhealthy` (503) while the database is unreachable.
P20.2 adds entity tags to images (`If-None-Match` → 304); P20.3 and
P20.4 were already done (P15.6c, P11.1).
P20.5 (segment reuse) was dropped: little gain for gigabytes of disk.
P20.9 (remote channels through rustpiped) is under way, against
rustpiped's integration guide: P20.9a, the rustpiped client in
foxden-providers, is done. P20.9b links accounts: the rustpiped address
(`/foxden/Rustpiped/Settings`, dashboard page), a user's key checked
against rustpiped (`/foxden/Users/{userId}/Rustpiped`, Settings,
Subscriptions tab), and an owned "Subscriptions" TV-shows library only
its owner sees (`libraries.owner_id`). P20.9c syncs it (the "Sync
rustpiped subscriptions" task, every 15 minutes and at linking):
YouTube channels as series, a season per year, videos as episodes,
pictures kept at sync. P20.9d plays them: `PlaybackInfo` answers
rustpiped's HLS master (capped to the client's bitrate) as a remote
source, direct played by HLS clients, transcoded from one variant
otherwise. P20.9e: opening an episode saves rustpiped's full
description and chapters; its subtitles are offered at play time.
P20.9f: Twitch channels are series, their live broadcasts episodes
while live (checked every 2 minutes). P20.9g shares resume positions
both ways with the user's rustpiped history.
P20.6 (DASH) is dropped and P20.7 (`/foxden/Sync`) postponed (user
decision). P20.8 is done: `docs/foxden-openapi.json` describes the `/foxden/`
routes (`cargo xtask foxden-openapi`). P20.9h waits on rustpiped's planned
parts.
P20.10 adds the 16 missing Library operations. Phase 21 (SyncPlay,
ADR 0064: the group keeps its own clock and late members catch up
alone): P21.1 serves the 22 SyncPlay operations and `GetUtcTime`
(381 of 388 operations now; the rest are lyrics and TMDB, which ADR
0060 leaves out).
P21.2 tests a group over real WebSockets (foxden-server `sync_play`); the
syncplayv2 conformance kit tests its own protocol extension and was
not run (ADR 0064).
P21.3 brings SyncPlay to our web client (ADR 0065): the SyncPlay page
and "Watch together" on items, a shell island holding the group's
WebSocket across page swaps, and the video player following the group,
with speed correction of small drift. P21.6 adds listening together:
the music bar follows a group playing tracks. P21.4 drives Jellyfin
Desktop's mpv from the group (video and music), tested with an emulated
mpv only.
P21.5a lets guests in through links (ADR 0066): a guest token acts as
the link's creator behind one gate (`foxden_api::guest_gate`) that allows
only the group's queue, its SyncPlay and the socket;
`/foxden/SyncPlay/GuestLinks` makes, lists and revokes links and lets
guests in. P21.5b adds the web client's side: links on the SyncPlay page,
and guest pages (a name, then the group's video or music), checked in
two headless browsers. Phase 21 is done. A security review of guest
tokens then closed ways past the gate (repeated `Ids`, trickplay's
`mediaSourceId`, acting for other users through an administrator's
link, other devices' encodings, legacy HLS by file name). A review of the
whole server followed. It fixed unenforced remote-access settings,
permission policies without the default checks, same-site form posts,
unbounded image sizes, `..` playlist folders, NFO images naming any file,
active attachment types, playlist deletion by non-owners, and parallel
login guesses. A second pass then tightened what Jellyfin leaves open
to any user: remote control, adding users to sessions, stopping other
devices' encodings, reading the server configuration and the task feed,
"now viewing" of other sessions or hidden items, hidden playlist
entries, resetting one's password without the current one, and sockets
outliving their token. The lower-priority hardening items follow, one
commit each: a per-user stream limit (`/foxden/Streaming/Settings`,
default 5), bounded downloads, a Content-Security-Policy with per-page
nonces, the offline page cache emptied at the sign-in page, a size
budget for the processed-image cache, and a ceiling of 50 guests per
link. All are done.
User-reported web client fixes and requests from testing follow
between plan steps. The latest: members of a SyncPlay group watch in a
room (`/web/syncplay/room/{id}`: the player at a theatre size, the
group and its guest links beside it, the live queue below).
Guests watch in the room too, and the player has "Playback Info"
(stats for nerds; sessions carry `TranscodingInfo`).
P20.9h is done: age-restricted videos rated 18 and members-only ones
dropped (both rechecked through rustpiped's batch lookup), channel art,
saved Twitch broadcasts as episodes (from ended broadcasts and a
channel's VODs of the last 90 days), and YouTube streams playing live
then as their recordings. P20.9 is done.
Phase 22 (lyrics) is split into a-e in PLAN.md. P22a finds a track's
lyrics file, or writes the lyrics of its tags to an `.lrc` file, as its
lyrics stream; tracks say `HasLyrics`. P22b serves them
(`GET /Audio/{itemId}/Lyrics`; foxden-core `Lyrics` reads LRC with word cues
and plain text as Jellyfin does). P22c uploads and deletes them (the
metadata folder only; deleted lyrics stay out of scans).
P22d1 adds LRCLIB as the lyrics provider, opt-in per music library
(ADR 0067): search, preview and download.
P22d2 adds Jellyfin's "Download missing lyrics" task over those
libraries, leaving tracks LRCLIB lacked for 30 days.
P22e shows the lyrics in foxden-web's Now Playing view (a Lyrics chip;
synced lines follow playback and seek on click). Phase 22 is done.
Phase 23 (parity gaps, user decision 2026-12-14) is planned as
P23.1-P23.8 in PLAN.md from an audit of Jellyfin's behaviour and
jellyfin-web against ours; books and photos are dropped as library
types (ADR 0068). P23.1a lets transcodes pick HEVC or AV1 when the
administrator allows it (the settings were never read), and master
playlists gain SDR fallback entries for copied HDR video and adaptive
bit rate entries for remote clients. P23.1b applies the item filters
that were accepted and ignored (`isHd`, `is4K`, sizes, `hasSubtitles`,
`videoTypes`, `is3D`, `isPlaceHolder`, `adjacentTo`). P23.1c is split:
P23.1c1 honours `AllowEmbeddedSubtitles`, `ChapterImageResolution` and
the slow response warning (with `X-Response-Time-ms`); P23.1c2 fills
a video's empty fields from its own tags, with the `EnableEmbedded*`
switches for titles and episode numbers, all offered on foxden-web's
library page. P23.1 is done. P23.2 drops books and photos (ADR 0068):
foxden-web no longer offers books libraries and calls home video
libraries "Videos", the importer leaves those items out (videos in a
photo album move to its parent), and their queries answer empty lists.
P23.3a scans music video libraries (the movie resolver's folders,
named after the files); P23.3b scans home video libraries (a `Video`
per file named after it, folders with videos below them as `Folder`
items); P23.3c scans mixed libraries (and untyped ones, as Jellyfin
does): folders with a season folder or `tvshow.nfo` are series, the
rest movies. P23.3d (foxden-web views for these libraries) was dropped:
foxden-web's folder view already shows them as jellyfin-web's stable
layout does. P23.4a gathers movies sharing an NFO `<set>` into collections after
scans (`AutomaticallyAddToCollection`, offered on foxden-web's library
page); P23.4b answers client discovery on UDP 7359. P23.4c gives
folders and albums without a primary image a child's; P23.4e gives
videos without one a frame of their own ("Screen Grabber"). P23.4d
gives locked collections their first member's picture and playlists
and genres a 2x2 collage (no library tiles, by the user's choice).
P23.4f
reads `.m3u`/`.m3u8` files in music and mixed libraries as open
playlists of their entries. P23.5a is split: P23.5a1 gives
administrators foxden-web's metadata editor (`/web/item/{id}/edit`, the
fields jellyfin-web shows per type, locks and external ids); P23.5a2
edits the credits there; P23.5b adds the image editor
(`/web/item/{id}/images`: upload, delete, backdrop order). P23.5c adds the
subtitle editor (`/web/item/{id}/subtitles`, linked for users managing
subtitles from the item menu). P23.5d adds the
lyrics editor (`/web/item/{id}/lyrics`: upload, delete, search and
download). P23.5e is split; P23.5e1 adds the "Add to
playlist" and "Add to collection" pages (`/web/add/playlist`,
`/web/add/collection`, linked from the item menu). P23.5e2 gives
playlists a details page listing their entries (moved and removed by
users who may edit them) and collections a folded list removing items.
P23.5e3 lets the music player's now-playing view
put the queue into a playlist. P23.5e is done.
The project is renamed Foxden (ADR 0069) in P23.R before the rest of
Phase 23. P23.R1 renames what users and machines see: the program
(`foxden`, `foxden import`), its data folder, our environment
variables (`FOXDEN_*`), the web client ("Foxden Web"), user agents and
our task keys. P23.R2 renames the crates `foxden-*` (and our cookies,
browser storage keys and test database names). P23.R3 moves our own
routes from `/rs/` to `/foxden/` (`FoxdenDoc`, `FOXDEN_ROUTE_TABLES`,
`docs/foxden-openapi.json`, string keys `Foxden*`). P23.R4 gives the web client the "Ember" theme (fox orange and amber
on warm near-black, docs/branding.md) and a placeholder fox mark; the
rename is done. docs/branding.md lists the images the user will
design. P23.5f is split. P23.5f1 gives an item's page a "⋯" menu with
jellyfin-web's entries and conditions (add to collection or playlist,
download and copy stream URL by `CanDownload`, delete by `CanDelete`,
the image, subtitle and lyrics editors, refresh metadata), its
music and SyncPlay queue entries included; delete and refresh are
pages of their own (`/web/delete`, `/web/refresh`, taking several
`id`s), downloads go through `/web/item/{id}/download` to the API.
P23.5f2 gives the cards' shared menu and the library's selection bar
the same entries (download on cards; the selection's delete by the
user's deletion policy, the cards' by each item's `CanDelete`), so
P23.5f is done. P23.5g is split: P23.5g1 adds the Profile settings
tab (`/web/settings/profile`: the user's image, also shown in the top
bar, and their password when they sign in with one); P23.5g2 adds the
forgot password pages linked from sign-in (`/web/login/forgot-password`
and `/pin`). P23.5 is done. P23.6 adds the seek bar's bubble (the time, the
chapter and the trickplay thumbnail under the pointer) and a
picture-in-picture button. P23.7a makes a user's browser a session other
clients control: it reports its capabilities, follows `Play`,
`Playstate` and the `GeneralCommand`s it lists in the video and music
players, and opens pages and shows messages on request. P23.7b1 makes the
dashboard's devices jellyfin-web's session cards (what plays and how,
play/pause, stop, a message); the "play on" choice and remote control
panel are dropped for now. P23.8 lists the smaller gaps the user chose,
P23.8a-P23.8m. P23.8a dates the user data of removed media (database
triggers) and `CleanupUserDataTask` deletes it after 90 days. P23.8b
adds the Folders view (`foxden_api::folders_view`, made on request; as a
parent it is the user root folder). P23.8c adds
`AudioNormalizationTask`: ffmpeg decodes, `foxden_media::Loudness`
measures (EBU R128), each file once, albums from their tracks' blocks;
values live in `item_loudness`, dropped by triggers when what they
measured changes. Scans now store the `REPLAYGAIN_TRACK_GAIN` tag.
P23.8d adds the library filter panel (`foxden_web::LibraryFilters`,
`FilterPanel`); P23.8e the Suggestions tab of movie, show and music
libraries (`LibrarySuggestions`) and the shows' Episodes tab; P23.8f
the shows' Networks tab and the music Album Artists, Artists and
Playlists tabs; P23.8g the Scenes row and the Media Info page; P23.8h
theme songs and videos (opt-in, display settings); P23.8i the backdrop
and logo screensavers (opt-in, kept in the browser as jellyfin-web
keeps them; the page script watches for idleness). P23.8j1 the rest of the display and home settings
(`DisplayChoices`; the libraries' order and places); P23.8j2a audio
normalization in the music player (`MusicGain`, Web Audio) and the
channel and width limits in the device profile (`ProfileLimits`);
P23.8j2b subtitle appearance (`SubtitleStyle`); P23.8k branding
(`PageBranding`: the custom CSS on every page, the login disclaimer,
the dashboard's branding page); P23.8l the dashboard's library
display and trickplay pages; P23.8m the user policy fields left out
(deletion, SyncPlay, access schedules, image); P23.8n per-library
audio and subtitle defaults (`library_track_defaults`, the
`LibraryTrackDefaults` extension); P23.8o the missing episode warning
on the "Up next" card; P23.8p1 the equalizer profiles on the server
(`/foxden/Users/{userId}/EqualizerProfiles`, AutoEQ import, the
`Equalizer` extension); P23.8p2 foxden-web's equalizer page and the
filters in the music and video players; P23.8q disc folders for badly
tagged albums (`/foxden/Library/Settings`); after the user's first
look at a release build, `/Items/Latest` shows series even for one
new episode (as albums), and music cards are square (a display setting,
on by default). The check-in's leftovers: a playlist's
`CanDelete` follows the delete rule (owner or administrator),
`LocalAddress` carries the port the server listens on, and the old
`jf` development databases are gone. People keep the id their name was
first stored with. Phase 24 (large libraries, user request 2026-12-17) has
started: P24.1 adds `scripts/measure-large-library.py` and the baseline
of a 120k-item library in docs/performance.md (the home page takes 1.1
s, mostly next up; scans 34 s, rescans 20 s). The home page's live
refresh now patches only what changed (it made the page blink after
each track change). P24.2a took Next Up from 960 ms to 74 ms (the home
page to 286 ms): outlines instead of full episodes, series in batches,
no quadratic `array_position`, and a query reshaped against
PostgreSQL's generic plans (docs/pitfalls.md). P24.2b filters a
library's items by their library column instead of the ancestor table
(home page 154 ms, most lists 30 to 60% faster). P24.2c checks each
by-name item's use and stops at the first (album artists 31 ms).
P24.2d groups Latest on outlines (latest shows 100 ms, its cutoff
query 48 ms of it). P24.2e makes foxden-web's library and item pages
run their independent API calls together (library pages 55-71 ms,
item pages 28-35 ms). P24.2f fixes a deadlock between libraries
scanned at once (shared genres and people were upserted in hash order,
locking rows they left alone). P24.3 measured it all again: home page
1121 to 174 ms, next up 960 to 83 ms, first scan 33.9 to 14.3 s,
unchanged rescan 19.8 to 10.6 s (docs/performance.md). A rescan's
peak memory (1.3 GB at 120k items) stays as it is (user decision).
Phase 24 is done. Phase 25 (resource use, user request 2026-12-17):
P25.1 adds `scripts/measure-resources.py` and its numbers in
docs/performance.md: 82 MiB and no CPU idle at start, 1.2% of a core
per direct stream, about 10% of a core, a tenth of the GPU and 200 MiB
of GPU memory per GPU transcode, ffmpeg taking every core while it
encodes ahead. The server keeps its peak memory when idle (414 MiB
after a scan, 592 after a rescan of 120k items), mostly free memory
glibc's malloc holds; jemalloc returned most of it in a test. The user
kept glibc's malloc (P25.2, no change); Phase 25 is done. Phase 26
(Unix integration, user request 2026-12-17; Windows stays
unsupported): P26.1 reads streamed files 256 KiB at a time (direct
play 216 MB/s to 2.9 GB/s, 9 to 0.5 CPU seconds a GB). The user
chose P26.2-P26.6 from the audit (io_uring and nginx
`X-Accel-Redirect` judged not worth it). P26.2 runs scans, scheduled
tasks and the picture queue on a second tokio runtime at nice 19
(`foxden_os::background`, new L1 crate `foxden-os`) with its own
database pool, and starts their ffmpeg lowered: on two cores requests
during a rescan keep their idle times (p95 24 ms, was 48-73). P26.3
speaks systemd's notify protocol (`foxden_os::SystemdNotifier`:
ready once the listeners are bound, watchdog pings from the main
runtime, stopping) and drops timestamps and colours from the console
log under the journal (colours only for a terminal); the unit in
docs/reverse-proxy.md is `Type=notify` with `WatchdogSec=30s`. P26.4
confines every ffmpeg started with a media file in Landlock
(`foxden_os::Confinement`, `EncodingJob::confinement`): it reads the
system, its inputs' folders and the server's cached subtitles and
fonts, writes its output folder only, and gets no TCP unless its input
is a URL; background ffmpeg is also lowered. `FOXDEN_SANDBOX=off` turns
it off (docs/deployment.md). P26.5 opens
streamed files with `POSIX_FADV_SEQUENTIAL`
(`foxden_os::readahead`). P26.6 sets
`TCP_NODELAY` on every TCP connection (foxden-server
`NoDelayListener`). Phase 26 is done. Phase 27 measured LTO and
PGO (docs/performance.md): release builds use fat LTO with one
codegen unit (scans about 13% less CPU, rebuilds minutes longer); no
PGO. Phase 28 took embedded subtitle extraction off the scan: the
probe hook queues files for one background worker
(`SubtitleExtractions::run_queue`), and files mkvmerge wrote are read
through their Cues (`MatroskaDemuxer::read_through_cues`). Phase 29
locks the whole server with Landlock before any thread starts
(`foxden_os::ProcessLock`, ADR 0070): writes only below its own
folders, programs only from system folders, ffmpeg's and its own;
`CanDelete` is false for media. P30.1 wrote the README; P30.2
published the alpha 0.1 release (tag `v0.1.0-alpha`, a pre-release:
the server and web client tarball with its checksum; the repository is
private, making it public is the user's call). Next: P30.3, portable
builds.
Waiting: P20.7 (a client of ours
polling full lists), P20.9c2 (a user wanting Shorts or upcoming
videos shown).
The oxideav-aac encoder improvements run in a separate session
(handoff in `.agent-tmp/`); this one only moves off the pinned commit
once upstream releases.
Phase 17 is done. P17.7e encodes
HLS audio natively (foxden-media `AudioSegments`): audio-only jobs and
copied or GPU video with AAC output, each segment encoded alone on one
frame grid; MP3 output and AAC sources beyond stereo AAC-LC stay with
ffmpeg.
P16.9d (the H.264 damaged block) is RADV's, fixed by Mesa MR 47259; it
closes once a Mesa release carries the fix.
Phase 16 runs on the user's Arch Linux laptop (AMD
APU) in a terminal session there (one session at a time on `main`;
docs/dev-environment.md, "Laptop").
Phase 17: P17.7a mixes channels natively (foxden-audio `ChannelMixer`,
foxden-media `AudioMix`), bit-exact with jellyfin-ffmpeg for every downmix
algorithm and `-ac`. P17.7b converts sample rates (foxden-audio
`Resampler`, a port of swresample's default resampler). P17.7c enables
AAC encoding (oxideav-aac's master, pinned) under the encoder harness's
damage-based lossy floor (ADR 0040). P17.7d runs one stream natively as
ffmpeg transcodes it (foxden-media `AudioTranscode`). P17.7e serves HLS
segments with that audio.
