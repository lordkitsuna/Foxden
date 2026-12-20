//! `local_images`: artwork files next to an item, found the way Jellyfin's
//! `LocalImageProvider` and `EpisodeLocalImageProvider` find them. The
//! caller lists the folders (no file system access here); the result is
//! in Jellyfin's order, which decides the first image of each type.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::IMAGE_EXTENSIONS;
use foxden_core::ImageType;
use foxden_core::ordinal_ignore_case;

/// Primary image names by item kind, in order.
const COMMON_NAMES: [&str; 4] = ["poster", "folder", "cover", "default"];
const MUSIC_NAMES: [&str; 6] = ["folder", "poster", "cover", "jacket", "default", "albumart"];
const PERSON_NAMES: [&str; 2] = ["folder", "poster"];
const SERIES_NAMES: [&str; 5] = ["poster", "folder", "cover", "default", "show"];
const VIDEO_NAMES: [&str; 5] = ["poster", "folder", "cover", "default", "movie"];

/// A directory entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderEntry {
    pub path: PathBuf,
    pub is_directory: bool,
    /// Bytes; empty files are never images.
    pub length: u64,
}

/// A found image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalImage {
    pub path: PathBuf,
    pub kind: ImageType,
}

/// The item kinds that pick images differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageOwnerKind {
    Movie,
    /// Other videos (music videos, home videos, trailers).
    Video,
    Series,
    Season,
    BoxSet,
    MusicAlbum,
    MusicArtist,
    PhotoAlbum,
    Person,
    /// Any other folder.
    Folder,
}

/// A season's place in its series folder.
#[derive(Debug, Clone, Copy)]
pub struct SeasonContext<'a> {
    pub number: i32,
    pub name: &'a str,
    /// The series folder's entries.
    pub series_entries: &'a [FolderEntry],
}

/// The item whose images are looked for.
#[derive(Debug, Clone, Copy)]
pub struct ImageOwner<'a> {
    pub kind: ImageOwnerKind,
    /// The item's path (its folder, or its file).
    pub path: &'a Path,
    /// Several items share the folder (`IsInMixedFolder`): only
    /// `<name>-<type>` files count.
    pub in_mixed_folder: bool,
    pub season: Option<SeasonContext<'a>>,
}

/// The images for `owner` among `entries` (its containing folder) and
/// `extrafanart` (that subfolder's entries, when it exists). Persons only
/// get a primary image.
#[must_use]
pub fn local_images(
    owner: &ImageOwner<'_>,
    entries: &[FolderEntry],
    extrafanart: &[FolderEntry],
) -> Vec<LocalImage> {
    let files = image_entries(entries, true);
    let mut images = Vec::new();
    if let Some(season) = owner
        .season
        .filter(|_| owner.kind == ImageOwnerKind::Season)
    {
        season_images_from_series(&season, &mut images);
    }
    let stem = owner_stem(owner);
    let prefix = format!("{stem}-");
    let finder = Finder {
        files: &files,
        prefix: &prefix,
        mixed: owner.in_mixed_folder,
    };
    primary_images(owner, &stem, &finder, &mut images);
    if owner.kind == ImageOwnerKind::Person {
        return images;
    }
    if finder
        .add_both("logo", ImageType::Logo, &mut images)
        .is_none()
    {
        finder.add_both("clearlogo", ImageType::Logo, &mut images);
    }
    finder.add_both("clearart", ImageType::Art, &mut images);
    let disc_names: &[&str] = match owner.kind {
        ImageOwnerKind::MusicAlbum => &["cdart", "disc"],
        ImageOwnerKind::Movie | ImageOwnerKind::Video | ImageOwnerKind::BoxSet => {
            &["disc", "cdart", "discart"]
        }
        _ => &[],
    };
    for name in disc_names {
        if finder
            .add_both(name, ImageType::Disc, &mut images)
            .is_some()
        {
            break;
        }
    }
    finder.add_both("banner", ImageType::Banner, &mut images);
    if finder
        .add_both("landscape", ImageType::Thumb, &mut images)
        .is_none()
    {
        finder.add_both("thumb", ImageType::Thumb, &mut images);
    }
    backdrops(&stem, &finder, extrafanart, &mut images);
    images
}

/// `EpisodeLocalImageProvider`: `<name>.<ext>` and `<name>-thumb.<ext>`
/// beside the episode, then in its `metadata` subfolder.
#[must_use]
pub fn episode_images(
    episode: &Path,
    entries: &[FolderEntry],
    metadata_entries: &[FolderEntry],
) -> Vec<LocalImage> {
    let stem = file_stem(episode);
    let thumb = format!("{stem}-thumb");
    let mut images = Vec::new();
    for entry in entries.iter().chain(metadata_entries) {
        if entry.is_directory || extension_index(&entry.path).is_none() {
            continue;
        }
        let name = file_stem(&entry.path);
        if ordinal_ignore_case::eq(&name, &stem) || ordinal_ignore_case::eq(&name, &thumb) {
            images.push(LocalImage {
                path: entry.path.clone(),
                kind: ImageType::Primary,
            });
        }
    }
    images
}

/// Image files (and, when asked, folders) in extension order, whatever
/// the extension's case (Jellyfin's `Array.IndexOf` misses `.JPG`, which
/// then sorts before `.png`).
fn image_entries(entries: &[FolderEntry], with_directories: bool) -> Vec<&FolderEntry> {
    let mut files: Vec<&FolderEntry> = entries
        .iter()
        .filter(|entry| {
            (with_directories && entry.is_directory) || extension_index(&entry.path).is_some()
        })
        .collect();
    files.sort_by_key(|entry| extension_index(&entry.path));
    files
}

/// The index of the path's extension among the image extensions,
/// ignoring case.
fn extension_index(path: &Path) -> Option<usize> {
    let extension = format!(".{}", path.extension()?.to_string_lossy());
    IMAGE_EXTENSIONS
        .iter()
        .position(|known| ordinal_ignore_case::eq(known, &extension))
}

/// `Path.GetFileNameWithoutExtension`.
fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The name `<name>.jpg` and `<name>-poster.jpg` start with: a video's
/// file name without its extension, a folder's whole name. Jellyfin
/// takes the extension off folder names too, so a folder "Mr. Robot"
/// looked for `Mr.jpg`.
fn owner_stem(owner: &ImageOwner<'_>) -> String {
    match owner.kind {
        ImageOwnerKind::Movie | ImageOwnerKind::Video => file_stem(owner.path),
        _ => owner
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// Looks up `<prefix><name>` files.
struct Finder<'a> {
    files: &'a [&'a FolderEntry],
    prefix: &'a str,
    mixed: bool,
}

impl Finder<'_> {
    /// `GetImage`: the first non-empty file whose stem is `prefix + name`,
    /// ignoring case.
    fn find(&self, name: &str, prefix: &str) -> Option<&FolderEntry> {
        self.files.iter().copied().find(|file| {
            if file.is_directory || file.length == 0 {
                return false;
            }
            let stem: Vec<char> = file_stem(&file.path).chars().collect();
            let (prefix_length, name_length) = (prefix.chars().count(), name.chars().count());
            if stem.len() != prefix_length + name_length {
                return false;
            }
            let head: String = stem[..prefix_length].iter().collect();
            let tail: String = stem[prefix_length..].iter().collect();
            ordinal_ignore_case::eq(&head, prefix) && ordinal_ignore_case::eq(&tail, name)
        })
    }

    fn add(
        &self,
        name: &str,
        prefix: &str,
        kind: ImageType,
        images: &mut Vec<LocalImage>,
    ) -> Option<()> {
        let file = self.find(name, prefix)?;
        images.push(LocalImage {
            path: file.path.clone(),
            kind,
        });
        Some(())
    }

    /// `<stem>-name`, and `name` alone unless the folder is mixed.
    fn add_both(&self, name: &str, kind: ImageType, images: &mut Vec<LocalImage>) -> Option<()> {
        let prefixed = self.add(name, self.prefix, kind, images);
        let plain = if self.mixed {
            None
        } else {
            self.add(name, "", kind, images)
        };
        prefixed.or(plain)
    }

    /// `name`, `name-1`.. `name-20` (stopping after three misses), with
    /// the stem prefix, then without it in an own folder.
    fn add_numbered(&self, first: &str, numbered: &str, images: &mut Vec<LocalImage>) {
        let mut prefixes = vec![self.prefix];
        if !self.mixed {
            prefixes.push("");
        }
        for prefix in prefixes {
            self.add(first, prefix, ImageType::Backdrop, images);
            let mut misses = 0;
            for index in 1..=20 {
                if self
                    .add(
                        &format!("{numbered}{index}"),
                        prefix,
                        ImageType::Backdrop,
                        images,
                    )
                    .is_none()
                {
                    misses += 1;
                    if misses >= 3 {
                        break;
                    }
                }
            }
        }
    }
}

/// `PopulatePrimaryImages`: a file named like the item, then the kind's
/// names with the stem prefix, then without it in an own folder.
fn primary_images(
    owner: &ImageOwner<'_>,
    stem: &str,
    finder: &Finder<'_>,
    images: &mut Vec<LocalImage>,
) {
    let names: &[&str] = match owner.kind {
        ImageOwnerKind::MusicAlbum | ImageOwnerKind::MusicArtist | ImageOwnerKind::PhotoAlbum => {
            &MUSIC_NAMES
        }
        ImageOwnerKind::Person => &PERSON_NAMES,
        ImageOwnerKind::Series => &SERIES_NAMES,
        ImageOwnerKind::Movie | ImageOwnerKind::Video => &VIDEO_NAMES,
        _ => &COMMON_NAMES,
    };
    if !stem.is_empty() && finder.add(stem, "", ImageType::Primary, images).is_some() {
        return;
    }
    for name in names {
        if finder
            .add(name, finder.prefix, ImageType::Primary, images)
            .is_some()
        {
            return;
        }
    }
    if !owner.in_mixed_folder {
        for name in names {
            if finder.add(name, "", ImageType::Primary, images).is_some() {
                return;
            }
        }
    }
}

/// `PopulateBackdrops`: `<stem>-fanart`, numbered fanart, background and
/// art, `extrafanart/`, then numbered backdrops.
fn backdrops(
    stem: &str,
    finder: &Finder<'_>,
    extrafanart: &[FolderEntry],
    images: &mut Vec<LocalImage>,
) {
    if !stem.is_empty() {
        let name = format!("{stem}-fanart");
        finder.add(&name, finder.prefix, ImageType::Backdrop, images);
        if !finder.mixed {
            finder.add(&name, "", ImageType::Backdrop, images);
        }
    }
    finder.add_numbered("fanart", "fanart-", images);
    finder.add_numbered("background", "background-", images);
    finder.add_numbered("art", "art-", images);
    let has_folder = finder.files.iter().any(|entry| {
        entry.is_directory
            && entry
                .path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("extrafanart"))
    });
    if has_folder {
        for entry in image_entries(extrafanart, false) {
            if entry.length > 0 {
                images.push(LocalImage {
                    path: entry.path.clone(),
                    kind: ImageType::Backdrop,
                });
            }
        }
    }
    finder.add_numbered("backdrop", "backdrop", images);
}

/// `PopulateSeasonImagesFromSeriesFolder`: `<season name>-poster` and
/// `season01-poster` (`season-specials-` for season 0) style files in the
/// series folder.
fn season_images_from_series(season: &SeasonContext<'_>, images: &mut Vec<LocalImage>) {
    let files = image_entries(season.series_entries, false);
    let finder = Finder {
        files: &files,
        prefix: "",
        mixed: true,
    };
    let name_prefix = season.name.replace(' ', "").to_lowercase();
    let marker = if season.number == 0 {
        "-specials".to_owned()
    } else {
        format!("{:02}", season.number)
    };
    let mut prefixes = vec![name_prefix.clone()];
    if !ordinal_ignore_case::eq(&name_prefix, &marker) {
        prefixes.push(format!("season{marker}"));
    }
    for prefix in prefixes {
        for (suffix, kind) in [
            ("-poster", ImageType::Primary),
            ("-fanart", ImageType::Backdrop),
            ("-banner", ImageType::Banner),
            ("-landscape", ImageType::Thumb),
        ] {
            finder.add(&format!("{prefix}{suffix}"), "", kind, images);
        }
    }
}
