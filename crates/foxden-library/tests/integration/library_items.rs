//! `library_items`: items, links, ancestors and keys from walked folders.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use chrono::TimeZone;
use chrono::Utc;
use foxden_core::ExtraType;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_library::build::BuildContext;
use foxden_library::build::ContentTypeOverride;
use foxden_library::build::ScannedItem;
use foxden_library::build::SortSettings;
use foxden_library::build::library_items;
use foxden_library::walk::WalkOptions;
use foxden_library::walk::walk;
use tempfile::TempDir;

const DATA_DIR: &str = "/var/lib/jellyfin";

struct Built {
    _dir: TempDir,
    root: PathBuf,
    library: Library,
    items: Vec<ScannedItem>,
}

impl Built {
    fn find(&self, kind: ItemKind, name: &str) -> &ScannedItem {
        self.items
            .iter()
            .find(|scanned| scanned.item.kind == kind && scanned.item.names.name == name)
            .unwrap_or_else(|| panic!("{kind:?} {name} in {:?}", self.names()))
    }

    fn names(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|scanned| format!("{:?} {}", scanned.item.kind, scanned.item.names.name))
            .collect()
    }

    fn id(&self, kind: ItemKind, relative: &str) -> ItemId {
        let path = self.root.join(relative);
        ItemId::from_key(kind, &path.to_string_lossy(), DATA_DIR, PathCase::Sensitive).expect("id")
    }
}

async fn build(library_type: LibraryType, files: &[&str]) -> Built {
    build_with(library_type, files, &[]).await
}

/// `build` with `ContentTypes` pairs: a folder relative to the media
/// folder ("" for itself) and a collection type.
async fn build_with(
    library_type: LibraryType,
    files: &[&str],
    content_types: &[(&str, &str)],
) -> Built {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("media");
    fs::create_dir_all(&root).expect("root");
    for relative in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, "12345").expect("file");
    }
    let tree = walk(&root, WalkOptions::default()).await.expect("walk");
    let mut overrides = Vec::new();
    for (folder, value) in content_types {
        let path = root.join(folder);
        let name = path.to_string_lossy();
        overrides.extend(ContentTypeOverride::from_pair(&name, value));
    }
    let library = Library {
        id: ItemId::from_uuid(uuid::Uuid::from_u128(7)),
        name: "Library".to_owned(),
        library_type: Some(library_type),
        options: LibraryOptions::default(),
    };
    let sort = SortSettings {
        remove_words: vec!["the".to_owned(), "a".to_owned(), "an".to_owned()],
        ..SortSettings::default()
    };
    let context = BuildContext {
        data_dir: Path::new(DATA_DIR),
        path_case: PathCase::Sensitive,
        sort: &sort,
        library: &library,
        now: Utc.timestamp_opt(1_700_000_000, 0).single().expect("time"),
        content_types: &overrides,
        metadata_language: "",
    };
    let items = library_items(&context, &[tree]);
    Built {
        _dir: dir,
        root,
        library,
        items,
    }
}

fn parent(item: &Item) -> Option<ItemId> {
    item.links.parent_id
}

async fn movies() -> Built {
    build(
        LibraryType::Movies,
        &[
            "The Heat (1995) {tmdb-949}/The Heat (1995).mkv",
            "The Heat (1995) {tmdb-949}/trailer.mp4",
        ],
    )
    .await
}

#[tokio::test]
async fn root_folders() {
    let built = movies().await;
    let [root, user_root, collection] = [&built.items[0], &built.items[1], &built.items[2]];
    assert_eq!(root.item.kind, ItemKind::AggregateFolder, "root first");
    assert_eq!(user_root.item.names.name, "Media Folders", "user root");
    assert_eq!(
        parent(&user_root.item),
        Some(root.item.id),
        "under the root"
    );
    assert_eq!(collection.item.id, built.library.id, "the library's id");
    assert_eq!(
        collection.ancestors,
        [user_root.item.id, root.item.id],
        "collection ancestors"
    );
}

#[tokio::test]
async fn movies_and_extras() {
    let built = movies().await;
    let movie = built.find(ItemKind::Movie, "The Heat");
    let movie_id = built.id(
        ItemKind::Movie,
        "The Heat (1995) {tmdb-949}/The Heat (1995).mkv",
    );
    assert_eq!(movie.item.id, movie_id, "Jellyfin's id");
    assert_eq!(
        parent(&movie.item),
        Some(built.library.id),
        "child of the library"
    );
    assert_eq!(
        movie.item.links.top_parent_id,
        Some(built.library.id),
        "top parent"
    );
    let roots = [built.items[1].item.id, built.items[0].item.id];
    assert_eq!(
        movie.ancestors,
        [built.library.id, roots[0], roots[1]],
        "ancestors"
    );
    assert_eq!(movie.item.media_type, Some(MediaType::Video), "video");
    assert_eq!(movie.item.dates.production_year, Some(1995), "year");
    assert_eq!(movie.item.names.sort_name, "heat", "sort name");
    assert_eq!(movie.item.user_data_key, "949", "TMDb first");
    assert_eq!(
        movie.item.presentation_unique_key,
        Some(movie_id.to_string()),
        "id key"
    );
    assert_eq!(
        movie.item.file.as_ref().and_then(|file| file.size),
        Some(5),
        "size"
    );
    let trailer = built.find(ItemKind::Video, "trailer");
    assert_eq!(
        trailer.item.extra_type,
        Some(ExtraType::Trailer),
        "extra type"
    );
    assert_eq!(trailer.item.links.owner_id, Some(movie_id), "owner");
    assert_eq!(parent(&trailer.item), None, "extras have no parent");
}

#[tokio::test]
async fn music_videos_are_named_after_their_files() {
    let built = build(
        LibraryType::MusicVideos,
        &[
            "Artist - Song (2001).mp4",
            "Band/Live (2005)/Band - Live at Home.mkv",
            "Band/Live (2005)/movie.nfo",
            "Band/Live (2005)/trailer.mp4",
        ],
    )
    .await;
    let loose = built.find(ItemKind::MusicVideo, "Artist - Song (2001)");
    assert_eq!(loose.item.dates.production_year, None, "no year parsed");
    assert_eq!(parent(&loose.item), Some(built.library.id));
    assert_eq!(loose.item.media_type, Some(MediaType::Video));
    let own = built.find(ItemKind::MusicVideo, "Band - Live at Home");
    assert!(own.nfo.is_some(), "its folder's movie.nfo");
    let trailer = built.find(ItemKind::Video, "trailer");
    assert_eq!(trailer.item.links.owner_id, Some(own.item.id), "its extra");
}

#[tokio::test]
async fn home_videos_keep_their_folders() {
    let built = build(
        LibraryType::HomeVideos,
        &[
            "Birthday (2019).mp4",
            "Holidays/2020/Beach.mkv",
            "Holidays/2020/Beach.nfo",
            "Holidays/2020/trailer.mkv",
            "Holidays/Photos/IMG_0001.jpg",
            "Holidays/folder.jpg",
        ],
    )
    .await;
    assert_eq!(
        built.names()[3..],
        [
            "Folder Holidays",
            "Folder 2020",
            "Video Birthday (2019)",
            "Video Beach"
        ],
        "photos-only folders and extras left out"
    );
    let loose = built.find(ItemKind::Video, "Birthday (2019)");
    assert_eq!(parent(&loose.item), Some(built.library.id));
    assert_eq!(loose.item.dates.production_year, None, "no year parsed");
    let holidays = built.find(ItemKind::Folder, "Holidays");
    assert_eq!(parent(&holidays.item), Some(built.library.id));
    assert!(holidays.item.is_folder);
    assert_eq!(holidays.item.images.len(), 1, "folder.jpg");
    let year = built.find(ItemKind::Folder, "2020");
    assert_eq!(parent(&year.item), Some(holidays.item.id));
    let beach = built.find(ItemKind::Video, "Beach");
    assert_eq!(parent(&beach.item), Some(year.item.id));
    assert_eq!(
        beach.ancestors[..2],
        [year.item.id, holidays.item.id],
        "ancestors"
    );
    assert!(beach.nfo.is_some(), "its NFO");
    assert_eq!(beach.item.media_type, Some(MediaType::Video));
}

#[tokio::test]
async fn folders_without_a_primary_take_a_childs() {
    let mut built = build(
        LibraryType::HomeVideos,
        &[
            "Trip/Day 1/Beach.mkv",
            "Trip/Day 1/Beach.jpg",
            "Trip/Day 1/Alpha.mkv",
            "Trip/Apple.mkv",
            "Trip/Apple.jpg",
            "Own/folder.jpg",
            "Own/Clip.mkv",
            "Own/Clip.jpg",
        ],
    )
    .await;
    foxden_library::build::primary_from_children(&mut built.items);
    let primary = |name: &str| {
        let folder = built.find(ItemKind::Folder, name);
        let images: Vec<(String, ImageSource)> = folder
            .item
            .images
            .iter()
            .filter(|image| image.kind == ImageType::Primary)
            .map(|image| {
                let file = image.path.rsplit('/').next().unwrap_or_default();
                (file.to_owned(), image.source)
            })
            .collect();
        images
    };
    let child = ImageSource::Child;
    assert_eq!(primary("Day 1"), [("Beach.jpg".to_owned(), child)]);
    assert_eq!(
        primary("Trip"),
        [("Apple.jpg".to_owned(), child)],
        "by sort name among everything below"
    );
    assert_eq!(
        primary("Own"),
        [("folder.jpg".to_owned(), ImageSource::Folder)],
        "its own artwork stays"
    );
}

async fn shows() -> Built {
    build(
        LibraryType::TvShows,
        &[
            "The Expanse {tvdb-280619}/Season 01/S01E01 Dulcinea.mkv",
            "The Expanse {tvdb-280619}/Bonus.mkv",
        ],
    )
    .await
}

#[tokio::test]
async fn series_and_seasons() {
    let built = shows().await;
    let series = built.find(ItemKind::Series, "The Expanse");
    let season = built.find(ItemKind::Season, "Season 1");
    let series_key = format!("280619-{}", built.library.id);
    assert_eq!(
        series.item.presentation_unique_key.as_deref(),
        Some(series_key.as_str()),
        "grouped series key"
    );
    assert_eq!(series.item.user_data_key, "280619", "TVDb first");
    assert_eq!(
        parent(&season.item),
        Some(series.item.id),
        "season under series"
    );
    assert_eq!(
        season.item.presentation_unique_key,
        Some(format!("{series_key}-001")),
        "season key"
    );
    assert_eq!(
        season.item.series_presentation_unique_key.as_deref(),
        Some(series_key.as_str()),
        "season's series key"
    );
    assert_eq!(season.item.names.sort_name, "0001", "season sort");
}

#[tokio::test]
async fn episodes() {
    let built = shows().await;
    let series = built.find(ItemKind::Series, "The Expanse");
    let season = built.find(ItemKind::Season, "Season 1");
    let episode = built.find(ItemKind::Episode, "Dulcinea");
    assert_eq!(
        parent(&episode.item),
        Some(season.item.id),
        "episode under season"
    );
    assert_eq!(
        (episode.item.links.series_id, episode.item.links.season_id),
        (Some(series.item.id), Some(season.item.id)),
        "episode links"
    );
    assert_eq!(episode.item.user_data_key, "280619001001", "episode key");
    assert_eq!(
        episode.item.names.sort_name, "001 - 0001 - Dulcinea",
        "episode sort"
    );
    let roots = [built.items[1].item.id, built.items[0].item.id];
    assert_eq!(
        episode.ancestors,
        [
            season.item.id,
            series.item.id,
            built.library.id,
            roots[0],
            roots[1]
        ],
        "ancestors"
    );
    let episodes = built
        .items
        .iter()
        .filter(|item| item.item.kind == ItemKind::Episode)
        .count();
    assert_eq!(
        episodes, 1,
        "the video outside a season folder is no episode"
    );
}

async fn songs() -> Built {
    build(
        LibraryType::Music,
        &[
            "Daft Punk/Discovery (2001)/01 - One More Time.flac",
            "Daft Punk/Single.mp3",
            "Loose.mp3",
        ],
    )
    .await
}

#[tokio::test]
async fn artists_and_albums() {
    let built = songs().await;
    let artist = built.find(ItemKind::MusicArtist, "Daft Punk");
    let album = built.find(ItemKind::MusicAlbum, "Discovery");
    assert_eq!(
        artist.item.presentation_unique_key.as_deref(),
        Some("Artist-Daft Punk"),
        "artist key"
    );
    assert_eq!(
        parent(&album.item),
        Some(artist.item.id),
        "album under artist"
    );
    assert_eq!(
        album.item.values.album_artists,
        ["Daft Punk"],
        "album artist from the folder"
    );
    assert_eq!(album.item.user_data_key, "Daft Punk-Discovery", "album key");
}

#[tokio::test]
async fn tracks() {
    let built = songs().await;
    let artist = built.find(ItemKind::MusicArtist, "Daft Punk");
    let album = built.find(ItemKind::MusicAlbum, "Discovery");
    let track = built.find(ItemKind::Audio, "01 - One More Time");
    assert_eq!(
        parent(&track.item),
        Some(album.item.id),
        "track under album"
    );
    assert_eq!(
        track
            .item
            .audio
            .as_ref()
            .and_then(|audio| audio.album.as_deref()),
        Some("Discovery"),
        "album name"
    );
    assert_eq!(
        track.item.user_data_key, "Daft Punk-Discovery-01 - One More Time",
        "song key"
    );
    assert_eq!(track.item.media_type, Some(MediaType::Audio), "audio");
    let single = built.find(ItemKind::Audio, "Single");
    assert_eq!(
        parent(&single.item),
        Some(artist.item.id),
        "track under the artist"
    );
    assert_eq!(
        single.item.values.album_artists,
        ["Daft Punk"],
        "the artist folder as album artist"
    );
    let loose = built.find(ItemKind::Audio, "Loose");
    assert_eq!(
        parent(&loose.item),
        Some(built.library.id),
        "loose track under the library"
    );
    assert!(loose.item.values.album_artists.is_empty(), "no artist");
}

/// The image files of an item, as (kind, file name).
fn images(scanned: &ScannedItem) -> Vec<(foxden_core::ImageType, String)> {
    scanned
        .item
        .images
        .iter()
        .map(|image| {
            let name = Path::new(&image.path).file_name().expect("name");
            (image.kind, name.to_string_lossy().into_owned())
        })
        .collect()
}

#[tokio::test]
async fn artwork_of_shows() {
    use foxden_core::ImageType::Backdrop;
    use foxden_core::ImageType::Primary;

    let shows = build(
        LibraryType::TvShows,
        &[
            "Show/poster.jpg",
            "Show/season01-poster.jpg",
            "Show/Season 01/Show - S01E01.mkv",
            "Show/Season 01/Show - S01E01-thumb.jpg",
            "Show/Season 01/fanart.jpg",
            "Show/Season 02/Show - S02E01.mkv",
            "Show/Season 02/metadata/Show - S02E01.jpg",
        ],
    )
    .await;
    assert_eq!(
        images(shows.find(ItemKind::Series, "Show")),
        [(Primary, "poster.jpg".to_owned())]
    );
    assert_eq!(
        images(shows.find(ItemKind::Season, "Season 1")),
        [
            (Primary, "season01-poster.jpg".to_owned()),
            (Backdrop, "fanart.jpg".to_owned())
        ],
        "from the series folder, then its own"
    );
    let first = shows
        .items
        .iter()
        .find(|item| item.item.index_number == Some(1) && item.item.kind == ItemKind::Episode);
    assert_eq!(
        images(first.expect("S01E01")),
        [(Primary, "Show - S01E01-thumb.jpg".to_owned())]
    );
    let second = shows
        .items
        .iter()
        .find(|item| item.item.parent_index_number == Some(2));
    assert_eq!(
        images(second.expect("S02E01")),
        [(Primary, "Show - S02E01.jpg".to_owned())],
        "metadata folder"
    );
}

#[tokio::test]
async fn artwork_of_music() {
    use foxden_core::ImageType::Primary;
    use foxden_core::ImageType::Thumb;

    let music = build(
        LibraryType::Music,
        &[
            "Band/folder.jpg",
            "Band/Album/01 Song.flac",
            "Band/Album/cover.jpg",
            "Band/Album/landscape.jpg",
        ],
    )
    .await;
    assert_eq!(
        images(music.find(ItemKind::MusicArtist, "Band")),
        [(Primary, "folder.jpg".to_owned())]
    );
    assert_eq!(
        images(music.find(ItemKind::MusicAlbum, "Album")),
        [
            (Primary, "cover.jpg".to_owned()),
            (Thumb, "landscape.jpg".to_owned())
        ]
    );
}

#[tokio::test]
async fn artwork_of_movies_in_shared_folders() {
    use foxden_core::ImageType::Primary;

    let movies = build(
        LibraryType::Movies,
        &[
            "A (2001).mkv",
            "A (2001)-poster.jpg",
            "poster.jpg",
            "B (2002).mkv",
        ],
    )
    .await;
    let mixed = movies
        .items
        .iter()
        .find(|item| item.item.kind == ItemKind::Movie && item.item.names.name.starts_with('A'));
    assert_eq!(
        images(mixed.expect("A")),
        [(Primary, "A (2001)-poster.jpg".to_owned())],
        "mixed folder: named only"
    );
    let other = movies
        .items
        .iter()
        .find(|item| item.item.kind == ItemKind::Movie && item.item.names.name.starts_with('B'));
    assert_eq!(
        images(other.expect("B")),
        [],
        "a shared poster.jpg is no one's"
    );
}

fn kinds(built: &Built) -> Vec<String> {
    let mut names: Vec<String> = built
        .items
        .iter()
        .filter(|scanned| scanned.item.kind != ItemKind::AggregateFolder)
        .filter(|scanned| {
            !matches!(
                scanned.item.kind,
                ItemKind::UserRootFolder | ItemKind::CollectionFolder
            )
        })
        .map(|scanned| format!("{:?} {}", scanned.item.kind, scanned.item.names.name))
        .collect();
    names.sort();
    names
}

const MIXED_FILES: [&str; 2] = [
    "Shows/Bluey (2018)/Season 01/Bluey (2018) - S01E01 - Magic Xylophone.mkv",
    "Films/Heat (1995)/Heat (1995).mkv",
];

#[tokio::test]
async fn content_types_resolve_folders_of_a_mixed_library() {
    let plain = build(LibraryType::Mixed, &MIXED_FILES).await;
    let expected = [
        "Episode Magic Xylophone",
        "Movie Heat",
        "Season Season 1",
        "Series Bluey",
    ];
    assert_eq!(kinds(&plain), expected, "found without overrides too");
    let typed = build_with(
        LibraryType::Mixed,
        &MIXED_FILES,
        &[("Shows", "tvshows"), ("Films/", "movies")],
    )
    .await;
    assert_eq!(kinds(&typed), expected);
    let library = typed.find(ItemKind::CollectionFolder, "Library").item.id;
    assert_eq!(
        typed.find(ItemKind::Movie, "Heat").item.links.parent_id,
        Some(library)
    );
    assert_eq!(
        typed.find(ItemKind::Series, "Bluey").item.links.parent_id,
        Some(library)
    );
}

#[tokio::test]
async fn mixed_libraries_tell_series_from_movies() {
    let built = build(
        LibraryType::Mixed,
        &[
            "Kids/Bluey (2018)/Specials/Bluey (2018) - S00E01 - Extra.mkv",
            "News (2020)/tvshow.nfo",
            "Alien (1979)/Alien (1979).mkv",
            "Loose (2001).mkv",
            "Season 02/Stray.mkv",
        ],
    )
    .await;
    assert_eq!(
        kinds(&built),
        [
            "Episode Extra",
            "Movie Alien",
            "Movie Loose",
            "Movie Season 02",
            "Season Specials",
            "Series Bluey",
            "Series News"
        ],
        "a season folder or tvshow.nfo makes a series, at any depth; a season folder at the top is a movie's own folder"
    );
}

#[tokio::test]
async fn the_innermost_content_type_wins() {
    let files = [
        "Heat (1995)/Heat (1995).mkv",
        "TV/Bluey (2018)/Season 01/Bluey (2018) - S01E01 - Magic Xylophone.mkv",
        "TV/Films/Alien (1979)/Alien (1979).mkv",
    ];
    let built = build_with(
        LibraryType::Movies,
        &files,
        &[
            ("TV", "tvshows"),
            ("TV/Films", "movies"),
            ("Nowhere", "music"),
        ],
    )
    .await;
    assert_eq!(
        kinds(&built),
        [
            "Episode Magic Xylophone",
            "Movie Alien",
            "Movie Heat",
            "Season Season 1",
            "Series Bluey"
        ]
    );
    let whole = build_with(LibraryType::Mixed, &MIXED_FILES[1..], &[("", "movies")]).await;
    assert_eq!(
        kinds(&whole),
        ["Movie Heat"],
        "an override on the media folder"
    );
    let photos = build_with(
        LibraryType::Movies,
        &MIXED_FILES[1..],
        &[("Films", "photos")],
    )
    .await;
    assert!(
        kinds(&photos).is_empty(),
        "no resolver for photos yet: {:?}",
        kinds(&photos)
    );
    let unknown = build_with(
        LibraryType::Movies,
        &MIXED_FILES[1..],
        &[("Films", "Movies")],
    )
    .await;
    assert_eq!(
        kinds(&unknown),
        ["Movie Heat"],
        "not a collection type: ignored"
    );
}
