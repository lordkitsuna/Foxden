//! `probe_media`: new and changed files probed, tags applied, unchanged
//! files left alone.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use chrono::TimeZone;
use chrono::Utc;
use foxden_core::EmbeddedSubtitleOptions;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaStreamType;
use foxden_core::PathCase;
use foxden_library::build::BuildContext;
use foxden_library::build::ChapterSettings;
use foxden_library::build::FallbackProbe;
use foxden_library::build::ImageFetchers;
use foxden_library::build::ProbeHook;
use foxden_library::build::ProbeOptions;
use foxden_library::build::ScannedItem;
use foxden_library::build::SortSettings;
use foxden_library::metadata::AudioTagOptions;
use foxden_library::metadata::EmbeddedVideoOptions;
use foxden_library::metadata::PersonIds;
use foxden_library::walk::WalkOptions;
use foxden_probe::ProbeResult;
use tempfile::TempDir;

const DATA_DIR: &str = "/var/lib/jellyfin";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

/// A library holding `files`: (path in the library, fixture or `None`
/// for a file that is no media).
async fn scan(
    library_type: LibraryType,
    files: &[(&str, Option<&str>)],
    stored: &HashMap<ItemId, Item>,
) -> (TempDir, Vec<ScannedItem>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("media");
    for (relative, source) in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        match source {
            Some(source) => fs::copy(fixture(source), &path).map(|_| ()).expect("copy"),
            None => fs::write(&path, "not media").expect("write"),
        }
    }
    let items = probe_library(&root, library_type, stored).await;
    (dir, items)
}

/// Walks, builds and probes the library at `root`.
async fn probe_library(
    root: &Path,
    library_type: LibraryType,
    stored: &HashMap<ItemId, Item>,
) -> Vec<ScannedItem> {
    probe_library_with(root, library_type, stored, &Setup::default()).await
}

/// How a test library is probed.
#[derive(Default)]
struct Setup<'a> {
    hook: Option<&'a ProbeHook>,
    fallback: Option<&'a FallbackProbe>,
    chapters: ChapterSettings,
    /// The internal metadata folder (a missing one when `None`).
    metadata_dir: Option<&'a Path>,
    /// Sidecars every file has hidden (ADR 0023).
    hidden: Vec<String>,
    /// The library's `AllowEmbeddedSubtitles` (all when `None`).
    embedded_subtitles: Option<EmbeddedSubtitleOptions>,
    /// The library's `EnableEmbedded*` switches.
    embedded_video: EmbeddedVideoOptions,
}

/// `probe_library` with a probe hook, chapter settings and a metadata
/// folder.
async fn probe_library_with(
    root: &Path,
    library_type: LibraryType,
    stored: &HashMap<ItemId, Item>,
    setup: &Setup<'_>,
) -> Vec<ScannedItem> {
    let library = Library {
        id: ItemId::from_uuid(uuid::Uuid::from_u128(7)),
        name: "Library".to_owned(),
        library_type: Some(library_type),
        options: LibraryOptions::default(),
    };
    let tree = foxden_library::walk::walk(root, WalkOptions::default())
        .await
        .expect("walk");
    let sort = SortSettings::default();
    let context = BuildContext {
        data_dir: Path::new(DATA_DIR),
        path_case: PathCase::Sensitive,
        sort: &sort,
        library: &library,
        now: Utc.timestamp_opt(1_700_000_000, 0).single().expect("time"),
        content_types: &[],
        metadata_language: "",
    };
    let trees = [tree];
    let mut items = foxden_library::build::library_items(&context, &trees);
    for scanned in &mut items {
        if let Some(file) = &mut scanned.item.file {
            file.hidden_sidecars.clone_from(&setup.hidden);
        }
    }
    let options = ProbeOptions {
        cache_dir: Path::new("/nonexistent/cache"),
        permits: &foxden_library::IoPermits::new(2),
        tag_options: AudioTagOptions::default(),
        person_ids: PersonIds {
            data_dir: Path::new(DATA_DIR),
            path_case: PathCase::Insensitive,
        },
        hook: setup.hook,
        fallback: setup.fallback,
        metadata_dir: setup
            .metadata_dir
            .unwrap_or(Path::new("/nonexistent/metadata")),
        refresh: None,
        chapters: &setup.chapters,
        embedded_subtitles: setup
            .embedded_subtitles
            .unwrap_or(EmbeddedSubtitleOptions::AllowAll),
        embedded_video: setup.embedded_video,
        image_fetchers: ImageFetchers::default(),
        walked: &trees,
        database: None,
    };
    foxden_library::build::probe_media(&mut items, stored, &options).await;
    items
}

/// A movie library probed with `hook`.
async fn probe_movies_with_hook(
    root: &Path,
    stored: &HashMap<ItemId, Item>,
    hook: &ProbeHook,
) -> Vec<ScannedItem> {
    let setup = Setup {
        hook: Some(hook),
        ..Setup::default()
    };
    probe_library_with(root, LibraryType::Movies, stored, &setup).await
}

fn find(items: &[ScannedItem], kind: ItemKind) -> Item {
    items
        .iter()
        .find(|scanned| scanned.item.kind == kind)
        .expect("item")
        .item
        .clone()
}

#[tokio::test]
async fn new_tracks_take_their_tags() {
    let (_dir, items) = scan(
        LibraryType::Music,
        &[("Folder Artist/Folder Album/01.mp3", Some("cbr_cover.mp3"))],
        &HashMap::new(),
    )
    .await;
    let track = find(&items, ItemKind::Audio);
    assert_eq!(track.names.name, "Mp3 Title", "title tag");
    assert_eq!(
        track
            .audio
            .as_ref()
            .and_then(|audio| audio.album.as_deref()),
        Some("Mp3 Album"),
        "album tag replaces the folder"
    );
    assert!(
        track.run_time_ticks.is_some_and(|ticks| ticks > 0),
        "run time"
    );
    assert_eq!(
        track
            .file
            .as_ref()
            .and_then(|file| file.container.as_deref()),
        Some("mp3"),
        "container"
    );
    assert!(
        track.values.artists.contains(&"Mp3 Artist".to_owned()),
        "artists: {:?}",
        track.values.artists
    );
}

#[tokio::test]
async fn new_videos_get_media_facts() {
    let (_dir, items) = scan(
        LibraryType::Movies,
        &[("Clip (2020)/Clip (2020).mp4", Some("h264_aac.mp4"))],
        &HashMap::new(),
    )
    .await;
    let movie = find(&items, ItemKind::Movie);
    let file = movie.file.expect("file data");
    assert!(file.width.is_some_and(|width| width > 0), "width: {file:?}");
    assert!(file.height.is_some_and(|height| height > 0), "height");
    assert!(file.total_bitrate.is_some(), "bit rate");
    assert_eq!(
        file.peak_bitrate, None,
        "two seconds: shorter than the peak window"
    );
    assert!(
        movie.run_time_ticks.is_some_and(|ticks| ticks > 0),
        "run time"
    );
    assert_eq!(movie.names.name, "Clip", "videos keep their names");
    assert!(!file.has_subtitles);
    let scanned = items
        .iter()
        .find(|scanned| scanned.item.kind == ItemKind::Movie)
        .expect("movie");
    let media = scanned.media.as_ref().expect("probed media");
    assert_eq!(media.item, movie.id);
    assert!(media.streams.len() >= 2, "{:?}", media.streams);
    let keyframes = scanned.keyframes.as_ref().expect("probed keyframes");
    assert_eq!(keyframes.item, movie.id);
    let data = keyframes.keyframes.as_ref().expect("an MP4 has keyframes");
    assert_eq!(data.keyframe_ticks, [0, 10_000_000], "one a second");
    assert_eq!(data.total_duration_ticks, 20_000_000);
}

#[tokio::test]
async fn subtitles_are_noted() {
    let (_dir, items) = scan(
        LibraryType::Movies,
        &[("Clip (2020)/Clip (2020).mkv", Some("h264_aac_subs.mkv"))],
        &HashMap::new(),
    )
    .await;
    let file = find(&items, ItemKind::Movie).file.expect("file data");
    assert!(file.has_subtitles);
}

/// What the hook saw of one probed file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HookCall {
    item: ItemId,
    file_name: String,
    subtitle_streams: usize,
}

#[tokio::test]
async fn the_hook_sees_each_probed_file() {
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let hook = {
        let calls = std::sync::Arc::clone(&calls);
        ProbeHook::new(move |probed| {
            let subtitle_streams = probed
                .result
                .streams
                .iter()
                .filter(|stream| stream.codec_type.as_deref() == Some("subtitle"))
                .count();
            calls.lock().expect("calls").push(HookCall {
                item: probed.item,
                file_name: probed
                    .path
                    .file_name()
                    .expect("name")
                    .to_string_lossy()
                    .into_owned(),
                subtitle_streams,
            });
        })
    };
    let (dir, _) = scan(
        LibraryType::Movies,
        &[("Clip (2020)/Clip (2020).mkv", Some("h264_aac_subs.mkv"))],
        &HashMap::new(),
    )
    .await;
    let root = dir.path().join("media");
    let items = probe_movies_with_hook(&root, &HashMap::new(), &hook).await;
    let movie = find(&items, ItemKind::Movie);
    let seen = std::mem::take(&mut *calls.lock().expect("calls"));
    assert_eq!(
        seen,
        [HookCall {
            item: movie.id,
            file_name: "Clip (2020).mkv".to_owned(),
            subtitle_streams: 2,
        }],
        "one call for the new file, with its probe"
    );
    let stored: HashMap<ItemId, Item> = [(movie.id, movie)].into();
    probe_movies_with_hook(&root, &stored, &hook).await;
    assert!(
        calls.lock().expect("calls").is_empty(),
        "an unchanged file is not probed, so the hook does not run"
    );
}

/// A movie with two sidecars and a sidecar of another video.
const SIDECAR_FILES: [(&str, Option<&str>); 4] = [
    ("Clip (2020)/Clip (2020).mkv", Some("h264_aac_subs.mkv")),
    (
        "Clip (2020)/Clip (2020).en.srt",
        Some("../subtitles/sidecars/movie.srt"),
    ),
    (
        "Clip (2020)/Clip (2020).Commentary.forced.ass",
        Some("../subtitles/sidecars/movie.ass"),
    ),
    (
        "Clip (2020)/Other.en.srt",
        Some("../subtitles/sidecars/movie.srt"),
    ),
];

/// What a sidecar test checks of a stream.
#[derive(Debug, PartialEq, Eq)]
struct StreamSummary<'a> {
    index: i32,
    codec: Option<&'a str>,
    is_external: bool,
    language: Option<&'a str>,
    title: Option<&'a str>,
    is_forced: bool,
}

fn summary(stream: &foxden_core::MediaStream) -> StreamSummary<'_> {
    StreamSummary {
        index: stream.index,
        codec: stream.codec.as_deref(),
        is_external: stream.is_external,
        language: stream.language.as_deref(),
        title: stream.title.as_deref(),
        is_forced: stream.flags.is_forced,
    }
}

fn probed_streams(items: &[ScannedItem]) -> &[foxden_core::MediaStream] {
    &items
        .iter()
        .find_map(|scanned| scanned.media.as_ref())
        .expect("probed")
        .streams
}

#[tokio::test]
async fn sidecars_become_external_streams_numbered_first() {
    let (dir, items) = scan(LibraryType::Movies, &SIDECAR_FILES, &HashMap::new()).await;
    let folder = dir.path().join("media/Clip (2020)");
    let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let file = find(&items, ItemKind::Movie).file.expect("file");
    let commentary = path("Clip (2020).Commentary.forced.ass");
    assert_eq!(
        file.sidecar_files,
        [commentary.clone(), path("Clip (2020).en.srt")],
        "matched sidecars, in listing order"
    );
    assert!(file.has_subtitles);
    let streams = probed_streams(&items);
    let first: Vec<StreamSummary<'_>> = streams.iter().take(3).map(summary).collect();
    let expected = |index, codec, is_external, language, title, is_forced| StreamSummary {
        index,
        codec: Some(codec),
        is_external,
        language,
        title,
        is_forced,
    };
    assert_eq!(
        first,
        [
            expected(0, "ass", true, None, Some("Commentary"), true),
            expected(1, "subrip", true, Some("eng"), None, false),
            expected(2, "h264", false, None, None, false),
        ],
        "sidecars from 0, the file's own streams after them"
    );
    assert_eq!(streams[0].path.as_deref(), Some(commentary.as_str()));
    assert_eq!(streams[2].path, None, "the file's own streams have no path");
}

#[tokio::test]
async fn disallowed_embedded_subtitles_are_left_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("media");
    for (relative, source) in SIDECAR_FILES {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        if let Some(source) = source {
            fs::copy(fixture(source), &path).expect("copy");
        }
    }
    let kinds = |items: &[ScannedItem]| -> Vec<(i32, bool, MediaStreamType)> {
        probed_streams(items)
            .iter()
            .map(|stream| (stream.index, stream.is_external, stream.kind))
            .collect()
    };
    let all = probe_library(&root, LibraryType::Movies, &HashMap::new()).await;
    let all = kinds(&all);
    assert!(
        all.iter()
            .any(|(_, external, kind)| !external && *kind == MediaStreamType::Subtitle),
        "the file has a text subtitle of its own: {all:?}"
    );
    for (allowed, embedded_kept) in [
        (EmbeddedSubtitleOptions::AllowText, true),
        (EmbeddedSubtitleOptions::AllowImage, false),
        (EmbeddedSubtitleOptions::AllowNone, false),
    ] {
        let setup = Setup {
            embedded_subtitles: Some(allowed),
            ..Setup::default()
        };
        let items = probe_library_with(&root, LibraryType::Movies, &HashMap::new(), &setup).await;
        let expected: Vec<_> = all
            .iter()
            .filter(|(_, external, kind)| {
                embedded_kept || *external || *kind != MediaStreamType::Subtitle
            })
            .copied()
            .collect();
        assert_eq!(
            kinds(&items),
            expected,
            "{allowed:?}: sidecars and indexes kept"
        );
        let file = find(&items, ItemKind::Movie).file.expect("file");
        assert!(file.has_subtitles, "{allowed:?}: the sidecars count");
    }
}

/// The movie's name after probing `files` with embedded titles on or off.
async fn embedded_title(files: &[(&str, Option<&str>)], titles: bool) -> String {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("media");
    for (relative, source) in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        match source {
            Some(source) => fs::copy(fixture(source), &path).map(|_| ()).expect("copy"),
            None => fs::write(&path, "<movie></movie>").expect("write"),
        }
    }
    let setup = Setup {
        embedded_video: EmbeddedVideoOptions {
            titles,
            ..EmbeddedVideoOptions::default()
        },
        ..Setup::default()
    };
    let items = probe_library_with(&root, LibraryType::Movies, &HashMap::new(), &setup).await;
    find(&items, ItemKind::Movie).names.name
}

#[tokio::test]
async fn embedded_titles_name_videos_without_an_nfo() {
    let video = ("Clip (2020)/Clip (2020).mkv", Some("h264_aac_subs.mkv"));
    assert_eq!(embedded_title(&[video], false).await, "Clip", "titles off");
    assert_eq!(
        embedded_title(&[video], true).await,
        "Probe fixture",
        "the title tag"
    );
    let nfo = ("Clip (2020)/Clip (2020).nfo", None);
    assert_eq!(
        embedded_title(&[video, nfo], true).await,
        "Clip",
        "an NFO's video"
    );
}

#[tokio::test]
async fn sidecar_changes_probe_again() {
    let (dir, items) = scan(LibraryType::Movies, &SIDECAR_FILES, &HashMap::new()).await;
    let movie = find(&items, ItemKind::Movie);
    let previous: HashMap<ItemId, Item> = [(movie.id, movie)].into();
    let root = dir.path().join("media");
    let again = probe_library(&root, LibraryType::Movies, &previous).await;
    assert!(
        again.iter().all(|scanned| scanned.media.is_none()),
        "unchanged file and sidecars: nothing probed"
    );
    let new_sidecar = root.join("Clip (2020)/Clip (2020).de.vtt");
    fs::copy(fixture("../subtitles/sidecars/movie.en.vtt"), new_sidecar).expect("copy");
    let changed = probe_library(&root, LibraryType::Movies, &previous).await;
    let external = probed_streams(&changed)
        .iter()
        .filter(|stream| stream.is_external)
        .count();
    assert_eq!(external, 3, "the new sidecar probes the video again");
}

#[tokio::test]
async fn unchanged_files_are_not_probed() {
    let files = [("Clip (2020)/Clip (2020).mp4", Some("h264_aac.mp4"))];
    let (dir, first) = scan(LibraryType::Movies, &files, &HashMap::new()).await;
    let mut stored = find(&first, ItemKind::Movie);
    let file = stored.file.as_mut().expect("file");
    file.container = Some("stored".to_owned());
    file.width = Some(1);
    file.has_subtitles = true;
    file.timestamp = Some(foxden_core::TransportStreamTimestamp::Zero);
    file.peak_bitrate = Some(7);
    // Same files, so the walk gives the same sizes and times.
    let previous: HashMap<ItemId, Item> = [(stored.id, stored.clone())].into();
    let items = probe_library(&dir.path().join("media"), LibraryType::Movies, &previous).await;
    let movie = find(&items, ItemKind::Movie);
    let file = movie.file.expect("file");
    assert_eq!(
        (file.container.as_deref(), file.width),
        (Some("stored"), Some(1)),
        "stored facts kept"
    );
    assert!(file.has_subtitles);
    assert_eq!(file.peak_bitrate, Some(7), "the stored peak kept");
    assert_eq!(
        file.timestamp,
        Some(foxden_core::TransportStreamTimestamp::Zero)
    );
    assert!(
        items.iter().all(|scanned| scanned.media.is_none()),
        "nothing to store"
    );
    let mut touched = stored;
    let file = touched.file.as_mut().expect("file");
    file.file_modified = file
        .file_modified
        .map(|time| time - chrono::Duration::seconds(1));
    let previous: HashMap<ItemId, Item> = [(touched.id, touched)].into();
    let items = probe_library(&dir.path().join("media"), LibraryType::Movies, &previous).await;
    let file = find(&items, ItemKind::Movie).file.expect("file");
    assert_ne!(
        file.container.as_deref(),
        Some("stored"),
        "a new write time is probed again"
    );
}

#[tokio::test]
async fn changed_tracks_merge_like_a_scan() {
    let files = [("Folder Artist/Folder Album/01.mp3", Some("cbr_cover.mp3"))];
    let (dir, first) = scan(LibraryType::Music, &files, &HashMap::new()).await;
    let mut stored = find(&first, ItemKind::Audio);
    stored.file.as_mut().expect("file").size = Some(1);
    if let Some(audio) = &mut stored.audio {
        audio.album = Some("Kept Album".to_owned());
    }
    let previous: HashMap<ItemId, Item> = [(stored.id, stored)].into();
    let second = probe_library(&dir.path().join("media"), LibraryType::Music, &previous).await;
    let track = find(&second, ItemKind::Audio);
    assert_eq!(track.names.name, "Mp3 Title", "the name is always taken");
    assert_eq!(
        track
            .audio
            .as_ref()
            .and_then(|audio| audio.album.as_deref()),
        Some("Folder Album"),
        "the album is only filled (the built folder album is not empty)"
    );
}

#[tokio::test]
async fn a_locked_tracks_tags_are_not_read() {
    let files = [("Folder Artist/Folder Album/01.mp3", Some("cbr_cover.mp3"))];
    let (dir, first) = scan(LibraryType::Music, &files, &HashMap::new()).await;
    let mut stored = find(&first, ItemKind::Audio);
    stored.file.as_mut().expect("file").size = Some(1);
    stored.is_locked = true;
    if let Some(audio) = &mut stored.audio {
        audio.normalization_gain = Some(-3.5);
    }
    let previous: HashMap<ItemId, Item> = [(stored.id, stored)].into();
    let second = probe_library(&dir.path().join("media"), LibraryType::Music, &previous).await;
    let track = find(&second, ItemKind::Audio);
    assert_ne!(
        track.names.name, "Mp3 Title",
        "AudioFileProber reads no tags into a locked item"
    );
    assert_eq!(
        track
            .audio
            .as_ref()
            .and_then(|audio| audio.normalization_gain),
        Some(-3.5),
        "the stored ReplayGain stays"
    );
    assert!(
        track.run_time_ticks.is_some_and(|ticks| ticks > 0),
        "the file's facts are still read"
    );
}

#[tokio::test]
async fn unreadable_files_get_no_facts() {
    let (_dir, items) = scan(LibraryType::Music, &[("A/B/01.mp3", None)], &HashMap::new()).await;
    let track = find(&items, ItemKind::Audio);
    assert_eq!(track.run_time_ticks, None, "no run time");
    assert_eq!(track.names.name, "01", "file name kept");
}

/// A hand-written ffprobe answer for a Matroska remux with DTS-HD MA
/// (foxden-probe's `ffprobe_json` tests).
fn ffprobe_answer() -> ProbeResult {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/ffprobe/dts_hd_ma_remux.ffprobe.json");
    ProbeResult::from_ffprobe_json(&fs::read(path).expect("the sample")).expect("it parses")
}

#[tokio::test]
async fn files_the_native_probe_leaves_go_to_the_fallback() {
    let (dir, _) = scan(
        LibraryType::Movies,
        &[
            ("Remux (2020)/Remux (2020).mkv", None),
            ("Clip (2021)/Clip (2021).mp4", Some("h264_aac.mp4")),
        ],
        &HashMap::new(),
    )
    .await;
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let fallback = {
        let asked = std::sync::Arc::clone(&asked);
        FallbackProbe::new(move |path: &Path| -> Result<ProbeResult, String> {
            let name = path.file_name().expect("name").to_string_lossy();
            asked.lock().expect("asked").push(name.into_owned());
            Ok(ffprobe_answer())
        })
    };
    let hooked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let hook = {
        let hooked = std::sync::Arc::clone(&hooked);
        ProbeHook::new(move |probed| {
            let name = probed.path.file_name().expect("name").to_string_lossy();
            hooked.lock().expect("hooked").push(name.into_owned());
        })
    };
    let setup = Setup {
        hook: Some(&hook),
        fallback: Some(&fallback),
        ..Setup::default()
    };
    let root = dir.path().join("media");
    let items = probe_library_with(&root, LibraryType::Movies, &HashMap::new(), &setup).await;
    assert_eq!(
        *asked.lock().expect("asked"),
        ["Remux (2020).mkv"],
        "only the file the native probe does not read goes to ffprobe"
    );
    assert_eq!(
        *hooked.lock().expect("hooked"),
        ["Clip (2021).mp4"],
        "the hook runs on native probes only"
    );
    let scanned = items
        .iter()
        .find(|scanned| scanned.item.names.name == "Remux")
        .expect("the remux");
    let movie = &scanned.item;
    assert_eq!(
        movie.run_time_ticks,
        Some(14_250_080_000),
        "ffprobe's duration"
    );
    let file = movie.file.as_ref().expect("file data");
    assert_eq!(file.container.as_deref(), Some("mkv"));
    assert_eq!((file.width, file.height), (Some(3840), Some(2160)));
    assert_eq!(file.total_bitrate, Some(57_860_000), "the streams' sum");
    assert_eq!(file.peak_bitrate, None, "ffprobe gives no peak");
    assert!(file.has_subtitles, "PGS and SubRip streams");
    let media = scanned.media.as_ref().expect("probed media");
    let audio: Vec<Option<&str>> = media
        .streams
        .iter()
        .filter(|stream| stream.kind == MediaStreamType::Audio)
        .map(|stream| stream.profile.as_deref())
        .collect();
    assert_eq!(audio, [Some("DTS-HD MA"), None], "DTS-HD MA and AC-3");
    assert_eq!(media.chapters.len(), 3, "ffprobe's chapters");
    assert_eq!(media.attachments.len(), 1, "the font");
    let keyframes = scanned.keyframes.as_ref().expect("keyframes row");
    assert_eq!(keyframes.keyframes, None, "ffprobe gives no keyframes");
}

#[tokio::test]
async fn a_failed_probe_records_nothing_about_the_file() {
    let (dir, items) = scan(LibraryType::Music, &[("A/B/01.mp3", None)], &HashMap::new()).await;
    let track = find(&items, ItemKind::Audio);
    let file = track.file.as_ref().expect("file data");
    assert_eq!(
        (file.size, file.file_modified),
        (None, None),
        "a new file: no size or write time, so the next scan probes it"
    );
    // What an earlier probe of the file, before it changed, recorded.
    let mut stored = track.clone();
    let then = Utc.timestamp_opt(1_600_000_000, 0).single().expect("time");
    let old_sidecars = vec!["/elsewhere/01.lrc".to_owned()];
    if let Some(file) = &mut stored.file {
        file.size = Some(1);
        file.file_modified = Some(then);
        file.sidecar_files.clone_from(&old_sidecars);
        file.container = Some("mp3".to_owned());
        file.total_bitrate = Some(128_000);
    }
    if let Some(audio) = &mut stored.audio {
        audio.normalization_gain = Some(-2.0);
    }
    let previous: HashMap<ItemId, Item> = [(stored.id, stored)].into();
    let second = probe_library(&dir.path().join("media"), LibraryType::Music, &previous).await;
    let track = find(&second, ItemKind::Audio);
    let file = track.file.clone().expect("file data");
    assert_eq!(
        (file.size, file.file_modified, file.sidecar_files),
        (Some(1), Some(then), old_sidecars),
        "the stored ones kept, so the next scan probes it again"
    );
    assert_eq!(
        (file.container.as_deref(), file.total_bitrate),
        (Some("mp3"), Some(128_000)),
        "the stored facts kept: a later scan finding the file unchanged keeps them"
    );
    assert_eq!(
        track.audio.and_then(|audio| audio.normalization_gain),
        Some(-2.0),
        "and the ReplayGain"
    );
}

#[tokio::test]
async fn videos_without_chapters_get_dummy_ones() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("media");
    let movie = root.join("Clip (2020)/Clip (2020).mkv");
    fs::create_dir_all(movie.parent().expect("parent")).expect("folder");
    fs::copy(fixture("keyframes_cues.mkv"), &movie).expect("copy");
    let setup = Setup {
        chapters: ChapterSettings {
            dummy_duration_seconds: 5,
            ui_culture: "de".to_owned(),
        },
        ..Setup::default()
    };
    let items = probe_library_with(&root, LibraryType::Movies, &HashMap::new(), &setup).await;
    let scanned = items
        .iter()
        .find(|scanned| scanned.item.kind == ItemKind::Movie)
        .expect("movie");
    let chapters = &scanned.media.as_ref().expect("probed media").chapters;
    let found: Vec<(i64, Option<&str>)> = chapters
        .iter()
        .map(|chapter| (chapter.start_position_ticks, chapter.name.as_deref()))
        .collect();
    assert_eq!(
        found,
        [(0, Some("Kapitel 1")), (50_000_000, Some("Kapitel 2"))],
        "twelve seconds hold two whole five-second chapters"
    );
}

/// The lyrics streams of the probed track.
fn lyric_streams(items: &[ScannedItem]) -> Vec<foxden_core::MediaStream> {
    probed_streams(items)
        .iter()
        .filter(|stream| stream.kind == foxden_core::MediaStreamType::Lyric)
        .cloned()
        .collect()
}

#[tokio::test]
async fn a_tracks_tag_lyrics_are_saved_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("media");
    let metadata = dir.path().join("metadata");
    let track = root.join("Artist/Album/01 Song.flac");
    fs::create_dir_all(track.parent().expect("parent")).expect("folder");
    fs::copy(fixture("lyrics.flac"), &track).expect("copy");
    let setup = Setup {
        metadata_dir: Some(&metadata),
        ..Setup::default()
    };
    let items = probe_library_with(&root, LibraryType::Music, &HashMap::new(), &setup).await;
    let streams = lyric_streams(&items);
    assert_eq!(streams.len(), 1, "one lyrics stream: {streams:?}");
    let saved = streams[0].path.clone().expect("a saved file");
    assert!(
        saved.starts_with(&*metadata.to_string_lossy()) && saved.ends_with("/01 Song.lrc"),
        "in the metadata folder: {saved}"
    );
    assert_eq!(
        fs::read_to_string(&saved).expect("saved"),
        "\n[00:00.50]First line\n[00:01.20]Second line\n",
        "as ATL formats synchronized lyrics"
    );
    assert_eq!(streams[0].index, 1, "after the file's own stream");
    let song = find(&items, ItemKind::Audio);
    assert_eq!(
        song.file.as_ref().map(|file| file.sidecar_files.clone()),
        Some(vec![saved.clone()]),
        "recorded as matched"
    );

    let previous: HashMap<ItemId, Item> = [(song.id, song)].into();
    let again = probe_library_with(&root, LibraryType::Music, &previous, &setup).await;
    assert!(
        again.iter().all(|scanned| scanned.media.is_none()),
        "the saved file is no change"
    );
}

#[tokio::test]
async fn a_lyrics_file_beats_the_tags() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("media");
    let metadata = dir.path().join("metadata");
    let track = root.join("Artist/Album/01 Song.flac");
    fs::create_dir_all(track.parent().expect("parent")).expect("folder");
    fs::copy(fixture("lyrics.flac"), &track).expect("copy");
    let own = root.join("Artist/Album/01 Song.de.txt");
    fs::write(&own, "Erste Zeile").expect("write");
    let setup = Setup {
        metadata_dir: Some(&metadata),
        ..Setup::default()
    };
    let items = probe_library_with(&root, LibraryType::Music, &HashMap::new(), &setup).await;
    let streams = lyric_streams(&items);
    assert_eq!(streams.len(), 1, "{streams:?}");
    assert_eq!(streams[0].path.as_deref(), Some(&*own.to_string_lossy()));
    assert_eq!(streams[0].language.as_deref(), Some("deu"));
    assert!(!streams[0].is_external, "as Jellyfin leaves it");
    assert!(!metadata.exists(), "nothing saved");
    assert!(
        !root.join("Artist/Album/01 Song.lrc").exists(),
        "nothing saved"
    );
}

#[tokio::test]
async fn deleted_lyrics_do_not_come_back_from_the_tags() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("media");
    let metadata = dir.path().join("metadata");
    let track = root.join("Artist/Album/01 Song.flac");
    fs::create_dir_all(track.parent().expect("parent")).expect("folder");
    fs::copy(fixture("lyrics.flac"), &track).expect("copy");
    let first = Setup {
        metadata_dir: Some(&metadata),
        ..Setup::default()
    };
    let items = probe_library_with(&root, LibraryType::Music, &HashMap::new(), &first).await;
    let saved = lyric_streams(&items)[0].path.clone().expect("saved");
    fs::remove_file(&saved).expect("deleted");
    let after_delete = Setup {
        metadata_dir: Some(&metadata),
        hidden: vec![saved.clone()],
        ..Setup::default()
    };
    let items = probe_library_with(&root, LibraryType::Music, &HashMap::new(), &after_delete).await;
    assert!(lyric_streams(&items).is_empty(), "no lyrics stream");
    assert!(!Path::new(&saved).exists(), "not written again");
}
