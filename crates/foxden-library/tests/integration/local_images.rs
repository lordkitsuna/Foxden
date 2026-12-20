//! `local_images` and `episode_images` on folder listings as Sonarr,
//! Radarr and Kodi lay them out.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ImageType;
use foxden_library::metadata;
use foxden_library::metadata::FolderEntry;
use foxden_library::metadata::ImageOwner;
use foxden_library::metadata::ImageOwnerKind;
use foxden_library::metadata::SeasonContext;

fn entries(folder: &str, names: &[&str]) -> Vec<FolderEntry> {
    let mut list = Vec::new();
    for name in names {
        list.push(FolderEntry {
            path: PathBuf::from(folder).join(name.trim_end_matches('/')),
            is_directory: name.ends_with('/'),
            length: if name.starts_with("empty") { 0 } else { 100 },
        });
    }
    list
}

fn found(images: &[metadata::LocalImage]) -> Vec<(String, ImageType)> {
    images
        .iter()
        .map(|image| {
            (
                image
                    .path
                    .file_name()
                    .expect("name")
                    .to_string_lossy()
                    .into_owned(),
                image.kind,
            )
        })
        .collect()
}

#[test]
fn radarr_movie_folder() {
    let folder = "/movies/Heat (1995)";
    let listing = entries(
        folder,
        &[
            "Heat (1995).mkv",
            "poster.jpg",
            "folder.png",
            "fanart.jpg",
            "fanart-1.jpg",
            "clearlogo.png",
            "landscape.jpg",
            "extrafanart/",
            "empty-banner.jpg",
        ],
    );
    let extra = entries(&format!("{folder}/extrafanart"), &["a.jpg", "notes.txt"]);
    let owner = ImageOwner {
        kind: ImageOwnerKind::Movie,
        path: Path::new("/movies/Heat (1995)/Heat (1995).mkv"),
        in_mixed_folder: false,
        season: None,
    };
    let images = metadata::local_images(&owner, &listing, &extra);
    assert_eq!(
        found(&images),
        [
            ("poster.jpg".to_owned(), ImageType::Primary),
            ("clearlogo.png".to_owned(), ImageType::Logo),
            ("landscape.jpg".to_owned(), ImageType::Thumb),
            ("fanart.jpg".to_owned(), ImageType::Backdrop),
            ("fanart-1.jpg".to_owned(), ImageType::Backdrop),
            ("a.jpg".to_owned(), ImageType::Backdrop),
        ]
    );
}

#[test]
fn mixed_folder_needs_the_prefix() {
    let listing = entries(
        "/movies",
        &["A.mkv", "A-poster.jpg", "poster.jpg", "A-fanart.jpg"],
    );
    let owner = ImageOwner {
        kind: ImageOwnerKind::Movie,
        path: Path::new("/movies/A.mkv"),
        in_mixed_folder: true,
        season: None,
    };
    let images = metadata::local_images(&owner, &listing, &[]);
    assert_eq!(
        found(&images),
        [
            ("A-poster.jpg".to_owned(), ImageType::Primary),
            ("A-fanart.jpg".to_owned(), ImageType::Backdrop)
        ]
    );
}

#[test]
fn season_images_from_the_series_folder() {
    let series = entries(
        "/tv/Show",
        &[
            "season01-poster.jpg",
            "season-specials-poster.jpg",
            "season01-banner.jpg",
        ],
    );
    let owner = ImageOwner {
        kind: ImageOwnerKind::Season,
        path: Path::new("/tv/Show/Season 1"),
        in_mixed_folder: false,
        season: Some(SeasonContext {
            number: 1,
            name: "Season 1",
            series_entries: &series,
        }),
    };
    let images = metadata::local_images(&owner, &[], &[]);
    assert_eq!(
        found(&images),
        [
            ("season01-poster.jpg".to_owned(), ImageType::Primary),
            ("season01-banner.jpg".to_owned(), ImageType::Banner)
        ]
    );
}

#[test]
fn episode_thumbs() {
    let folder = entries(
        "/tv/Show/Season 1",
        &[
            "S01E01.mkv",
            "S01E01-thumb.jpg",
            "S01E02-thumb.jpg",
            "metadata/",
        ],
    );
    let metadata_folder = entries("/tv/Show/Season 1/metadata", &["S01E01.jpg"]);
    let images = metadata::episode_images(
        Path::new("/tv/Show/Season 1/S01E01.mkv"),
        &folder,
        &metadata_folder,
    );
    assert_eq!(
        found(&images),
        [
            ("S01E01-thumb.jpg".to_owned(), ImageType::Primary),
            ("S01E01.jpg".to_owned(), ImageType::Primary)
        ]
    );
}

#[test]
fn people_get_only_a_primary_image() {
    let listing = entries("/people/Ann", &["folder.jpg", "fanart.jpg", "logo.png"]);
    let owner = ImageOwner {
        kind: ImageOwnerKind::Person,
        path: Path::new("/people/Ann"),
        in_mixed_folder: false,
        season: None,
    };
    let images = metadata::local_images(&owner, &listing, &[]);
    assert_eq!(
        found(&images),
        [("folder.jpg".to_owned(), ImageType::Primary)]
    );
}

#[test]
fn numbering_extension_order_and_mixed_folders() {
    let listing = entries(
        "/m/A",
        &[
            "poster.jpg",
            "poster.png",
            "fanart-1.jpg",
            "fanart-5.jpg",
            "banner.jpg",
            "A-banner.jpg",
        ],
    );
    let own = ImageOwner {
        kind: ImageOwnerKind::Movie,
        path: Path::new("/m/A/A.mkv"),
        in_mixed_folder: false,
        season: None,
    };
    let images = metadata::local_images(&own, &listing, &[]);
    assert_eq!(
        found(&images),
        [
            ("poster.png".to_owned(), ImageType::Primary),
            ("A-banner.jpg".to_owned(), ImageType::Banner),
            ("banner.jpg".to_owned(), ImageType::Banner),
            ("fanart-1.jpg".to_owned(), ImageType::Backdrop),
        ],
        "PNG before JPEG; numbering stops after three misses"
    );
    let mixed = ImageOwner {
        in_mixed_folder: true,
        ..own
    };
    let banners: Vec<_> = found(&metadata::local_images(&mixed, &listing, &[]))
        .into_iter()
        .filter(|(_, kind)| *kind == ImageType::Banner)
        .collect();
    assert_eq!(banners, [("A-banner.jpg".to_owned(), ImageType::Banner)]);
}

#[test]
fn a_folder_with_a_dot_in_its_name_finds_its_named_image() {
    // Jellyfin took "Mr. Robot" for a file named "Mr" with an extension.
    let folder = "/shows/Dr. Odd (2001)";
    let listing = entries(folder, &["Mr.jpg", "Dr. Odd (2001).jpg"]);
    let owner = ImageOwner {
        kind: ImageOwnerKind::Series,
        path: Path::new(folder),
        in_mixed_folder: false,
        season: None,
    };
    let images = metadata::local_images(&owner, &listing, &[]);
    assert_eq!(
        found(&images),
        [("Dr. Odd (2001).jpg".to_owned(), ImageType::Primary)]
    );
}

#[test]
fn upper_case_extensions_keep_the_extension_order() {
    // Jellyfin missed `.JPG` in its list and so put it before `.png`.
    let listing = entries(
        "/movies/A (2001)",
        &["A (2001).mkv", "poster.JPG", "poster.png"],
    );
    let owner = ImageOwner {
        kind: ImageOwnerKind::Movie,
        path: Path::new("/movies/A (2001)/A (2001).mkv"),
        in_mixed_folder: false,
        season: None,
    };
    let images = metadata::local_images(&owner, &listing, &[]);
    assert_eq!(
        found(&images),
        [("poster.png".to_owned(), ImageType::Primary)]
    );
}
