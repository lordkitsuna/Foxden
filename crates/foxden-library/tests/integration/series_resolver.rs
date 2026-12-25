//! `resolve_series` on Sonarr-style folders.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use chrono::NaiveDate;
use foxden_core::ExtraType;
use foxden_library::resolve;
use foxden_library::resolve::ResolvedEpisode;
use foxden_library::resolve::ResolvedSeries;
use foxden_library::walk::WalkOptions;
use foxden_library::walk::walk;
use tempfile::TempDir;

async fn shows(files: &[&str]) -> (TempDir, PathBuf, Vec<ResolvedSeries>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("tv");
    fs::create_dir_all(&root).expect("root");
    for relative in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, "x").expect("file");
    }
    let tree = walk(&root, WalkOptions::default()).await.expect("walk");
    let found = resolve::resolve_series(&tree, "Specials");
    (dir, root, found)
}

/// An episode's file name and numbers.
#[derive(Debug, PartialEq, Eq)]
struct Numbers {
    file: String,
    season: Option<i32>,
    episode: Option<i32>,
    end: Option<i32>,
}

fn numbered(file: &str, season: Option<i32>, episode: Option<i32>, end: Option<i32>) -> Numbers {
    Numbers {
        file: file.to_owned(),
        season,
        episode,
        end,
    }
}

fn numbers(series: &ResolvedSeries) -> Vec<Numbers> {
    series
        .episodes
        .iter()
        .map(|episode| Numbers {
            file: file_name(&episode.path),
            season: episode.parent_index_number,
            episode: episode.index_number,
            end: episode.index_number_end,
        })
        .collect()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .expect("a file name")
        .to_string_lossy()
        .into_owned()
}

fn episode<'a>(series: &'a ResolvedSeries, name: &str) -> &'a ResolvedEpisode {
    series
        .episodes
        .iter()
        .find(|episode| file_name(&episode.path) == name)
        .expect("the episode")
}

const EXPANSE: &[&str] = &[
    "The Expanse (2015) {tvdb-280619}/tvshow.nfo",
    "The Expanse (2015) {tvdb-280619}/poster.jpg",
    "The Expanse (2015) {tvdb-280619}/theme.mp3",
    "The Expanse (2015) {tvdb-280619}/Season 01/S01E01 Dulcinea.mkv",
    "The Expanse (2015) {tvdb-280619}/Season 01/S01E01 Dulcinea.nfo",
    "The Expanse (2015) {tvdb-280619}/Season 01/S01E02-E03 The Big Empty.mkv",
    "The Expanse (2015) {tvdb-280619}/Season 01/season.nfo",
    "The Expanse (2015) {tvdb-280619}/Season 01/Extras/Behind S01E01.mkv",
    "The Expanse (2015) {tvdb-280619}/Specials/S00E01 Recap.mkv",
    "The Expanse (2015) {tvdb-280619}/Featurettes/Making Of.mkv",
];

#[tokio::test]
async fn a_sonarr_series() {
    let (_dir, root, found) = shows(EXPANSE).await;
    assert_eq!(found.len(), 1, "one series");
    let series = &found[0];
    let folder = root.join("The Expanse (2015) {tvdb-280619}");
    assert_eq!(series.path, folder, "path");
    assert_eq!(
        (series.name.as_str(), series.production_year),
        ("The Expanse", Some(2015)),
        "name"
    );
    assert_eq!(series.provider_ids.get("Tvdb"), Some("280619"), "tvdb tag");
    assert_eq!(series.nfo, Some(folder.join("tvshow.nfo")), "tvshow.nfo");
    let seasons: Vec<(Option<i32>, &str, bool)> = series
        .seasons
        .iter()
        .map(|season| {
            (
                season.index_number,
                season.name.as_str(),
                season.nfo.is_some(),
            )
        })
        .collect();
    assert_eq!(
        seasons,
        [(Some(1), "Season 1", true), (Some(0), "Specials", false)],
        "seasons"
    );
}

#[tokio::test]
async fn sonarr_episodes_and_extras() {
    let (_dir, root, found) = shows(EXPANSE).await;
    let series = &found[0];
    let folder = root.join("The Expanse (2015) {tvdb-280619}");
    assert_eq!(
        numbers(series),
        [
            numbered("S01E01 Dulcinea.mkv", Some(1), Some(1), None),
            numbered("S01E02-E03 The Big Empty.mkv", Some(1), Some(2), Some(3)),
            numbered("S00E01 Recap.mkv", Some(0), Some(1), None),
        ],
        "episodes, extras folders skipped"
    );
    let first = episode(series, "S01E01 Dulcinea.mkv");
    assert_eq!(first.name, "Dulcinea", "title");
    assert_eq!(first.season, folder.join("Season 01"), "season folder");
    assert!(first.nfo.is_some(), "episode NFO");
    let extras: Vec<(String, ExtraType)> = series
        .extras
        .iter()
        .map(|extra| (file_name(&extra.path), extra.extra_type))
        .collect();
    assert_eq!(
        extras,
        [
            ("Making Of.mkv".to_owned(), ExtraType::Featurette),
            ("theme.mp3".to_owned(), ExtraType::ThemeSong),
        ],
        "series extras"
    );
}

#[tokio::test]
async fn daily_and_unnumbered_episodes() {
    let (_dir, _root, found) = shows(&[
        "Daily Show/Season 2013/Daily Show 2013-10-30 Guest.mkv",
        "Daily Show/Season 2013/Clip.mkv",
        "Numbered/Season 01/S02E05 Title.mkv",
        "Numbered/Season 01/Episode Five.mkv",
    ])
    .await;
    let daily = &found[0];
    let guest = episode(daily, "Daily Show 2013-10-30 Guest.mkv");
    assert_eq!(
        guest.premiere_date,
        NaiveDate::from_ymd_opt(2013, 10, 30),
        "air date"
    );
    assert_eq!(
        guest.parent_index_number,
        Some(2013),
        "season folder number"
    );
    assert_eq!(
        episode(daily, "Clip.mkv").parent_index_number,
        Some(2013),
        "from the folder"
    );
    let numbered_show = &found[1];
    assert_eq!(
        numbers(numbered_show),
        [
            numbered("Episode Five.mkv", Some(1), None, None),
            numbered("S02E05 Title.mkv", Some(2), Some(5), None),
        ],
        "the file's season wins over the folder's; else the folder's"
    );
    assert_eq!(
        episode(numbered_show, "Episode Five.mkv").name,
        "Episode Five",
        "stem as name"
    );
}

/// Videos outside season folders are no episodes: loose in the series
/// folder or in a folder that is no season (Jellyfin would make virtual
/// seasons for them).
#[tokio::test]
async fn folders_that_are_not_seasons() {
    let (_dir, _root, found) = shows(&[
        "Show/S01E01 Pilot/S01E01 Pilot.mkv",
        "Show/Season 01/Part A/S01E02 Two.mkv",
        "Show/S01E03 Loose.mkv",
        "Show/Episode Four.mkv",
        "Show/trailer.mkv",
        "Loose.mkv",
    ])
    .await;
    assert_eq!(found.len(), 1, "top-level files are not series");
    let show = &found[0];
    let seasons: Vec<Option<i32>> = show
        .seasons
        .iter()
        .map(|season| season.index_number)
        .collect();
    assert_eq!(seasons, [Some(1)], "an episode-named folder is no season");
    let nested = episode(show, "S01E02 Two.mkv");
    assert!(
        nested.season.ends_with("Season 01"),
        "nested episodes keep their season"
    );
    assert_eq!(
        show.episodes.len(),
        1,
        "only the season folder's; the trailer is an extra: {:?}",
        show.episodes
    );
    assert_eq!(show.extras.len(), 1, "trailer");
}

/// `EpisodeResolverTest.Resolve_GivenVideoInExtrasFolder_DoesNotResolveToEpisode`
/// and `Resolve_GivenVideoInExtrasSeriesFolder_ResolvesToEpisode`.
#[tokio::test]
async fn resolve_given_video_in_extras_folder_and_extras_series_folder() {
    let (_dir, _root, found) = shows(&[
        "All My Children/Season 01/Extras/All My Children S01E01 - Behind The Scenes.mkv",
        "Extras/Season 01/Extras S01E01.mkv",
    ])
    .await;
    assert!(
        found[0].episodes.is_empty(),
        "a video in an extras folder is no episode"
    );
    assert_eq!(found[1].name, "Extras", "a series may be named Extras");
    assert_eq!(found[1].episodes.len(), 1, "and has episodes");
}

/// ADR 0080: an episode file named as another with ` - {name}` at the
/// end is a version of that episode, not an episode of its own.
#[tokio::test]
async fn episode_versions_join_their_episode() {
    let (_dir, _root, found) = shows(&[
        "Show/Season 01/Show - S01E01 - Pilot.mkv",
        "Show/Season 01/Show - S01E01 - Pilot.nfo",
        "Show/Season 01/Show - S01E01 - Pilot - Dub.mkv",
        "Show/Season 01/Show - S01E01 - Pilot - 2160p.mkv",
        "Show/Season 01/Show - S01E02 - Second.mkv",
        "Show/Season 01/Show - S01E03 - Third - Dub.mkv",
    ])
    .await;
    let series = &found[0];
    assert_eq!(
        numbers(series),
        [
            numbered("Show - S01E01 - Pilot.mkv", Some(1), Some(1), None),
            numbered("Show - S01E02 - Second.mkv", Some(1), Some(2), None),
            numbered("Show - S01E03 - Third - Dub.mkv", Some(1), Some(3), None),
        ],
        "one episode per main file; a lone version stands for its episode"
    );
    let pilot = episode(series, "Show - S01E01 - Pilot.mkv");
    let versions: Vec<String> = pilot.versions.iter().map(|path| file_name(path)).collect();
    assert_eq!(
        versions,
        [
            "Show - S01E01 - Pilot - 2160p.mkv",
            "Show - S01E01 - Pilot - Dub.mkv"
        ]
    );
    assert!(pilot.nfo.is_some(), "the main file's NFO");
    assert!(
        episode(series, "Show - S01E02 - Second.mkv")
            .versions
            .is_empty()
    );
}
