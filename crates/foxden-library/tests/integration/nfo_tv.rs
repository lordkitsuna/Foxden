//! Series and episode NFOs from Sonarr (`testdata/nfo`).

use std::fs;
use std::path::PathBuf;

use foxden_core::SeriesStatus;
use foxden_library::metadata;

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/nfo")
        .join(name);
    fs::read_to_string(path).expect("fixture exists")
}

#[test]
fn sonarr_series() {
    let series = metadata::read_series(&fixture("sonarr-tvshow.nfo"));
    assert_eq!(series.common.names.name.as_deref(), Some("Spice and Wolf"));
    assert_eq!(series.status, Some(SeriesStatus::Ended));
    // `<id>81178</id>` is not an IMDb id; the uniqueids give the rest.
    let ids = &series.common.provider_ids;
    assert_eq!(ids.get("Tvdb"), Some("81178"));
    assert_eq!(ids.get("Imdb"), Some("tt1158671"));
    assert_eq!(ids.get("TvMaze"), Some("6608"));
    assert_eq!(series.common.genres.len(), 7);
    assert!(series.common.dates.end_date.is_some(), "enddate");
    let first = &series.common.people[0];
    assert_eq!(
        (first.person.name.as_str(), first.sort_order),
        ("Jun Fukuyama", None),
        "document order"
    );
}

#[test]
fn sonarr_episode() {
    let episode = metadata::read_episode(&fixture("sonarr-episode.nfo"));
    assert_eq!(episode.numbers.season, Some(1));
    assert_eq!(episode.numbers.episode, Some(1));
    assert_eq!(episode.numbers.episode_end, None);
    assert_eq!(
        episode.common.names.name.as_deref(),
        Some("Wolf and Best Clothes")
    );
    assert_eq!(episode.common.provider_ids.get("Tvdb"), Some("348910"));
}

#[test]
fn sonarr_multi_episode() {
    let episode = metadata::read_episode(&fixture("sonarr-multi-episode.nfo"));
    assert_eq!(episode.numbers.episode, Some(1));
    assert_eq!(episode.numbers.episode_end, Some(2));
    assert_eq!(
        episode.common.names.name.as_deref(),
        Some("The Ed-Touchables / Nagged to Ed")
    );
    let overview = episode.common.overview.expect("overview");
    assert!(
        overview.starts_with("It seems that someone") && overview.contains(" / "),
        "joined: {overview}"
    );
    assert_eq!(
        episode.common.provider_ids.get("Tvdb"),
        Some("245315"),
        "ids from the first episode"
    );
}

#[test]
fn multi_episode_end_is_the_highest() {
    let document = "<episodedetails><title>A</title><episode>3</episode><episodenumberend>5</episodenumberend></episodedetails>\
                    <episodedetails><title>C</title><episode>6</episode></episodedetails>\
                    <episodedetails><episode>4</episode></episodedetails>";
    let episode = metadata::read_episode(document);
    assert_eq!(episode.numbers.episode_end, Some(6));
    assert_eq!(
        episode.common.names.name.as_deref(),
        Some("A / C"),
        "missing names are skipped"
    );
}
