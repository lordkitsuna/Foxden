//! The common NFO fields on the *arr fixtures in `testdata/nfo`.

use std::fs;
use std::path::PathBuf;

use foxden_core::ImageType;
use foxden_core::PersonKind;
use foxden_library::metadata;
use foxden_library::metadata::ImageLocation;
use foxden_library::metadata::NfoData;

fn read(name: &str) -> NfoData {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/nfo")
        .join(name);
    let text = fs::read_to_string(path).expect("fixture exists");
    let roots = metadata::parse_roots(&text);
    let mut data = NfoData::default();
    for child in roots[0].elements() {
        metadata::apply_common(child, &mut data);
    }
    data
}

#[test]
fn radarr_movie() {
    let movie = read("radarr-movie.nfo");
    assert_eq!(
        movie.names.name.as_deref(),
        Some("Ant-Man and the Wasp: Quantumania")
    );
    assert_eq!(
        movie.names.forced_sort_name.as_deref(),
        Some("antman and the wasp quantumania")
    );
    assert_eq!(
        movie.ratings.community_rating,
        Some(6.194),
        "<rating> after <ratings>"
    );
    assert_eq!(movie.ratings.critic_rating, Some(46.0), "tomatometer");
    assert_eq!(movie.ratings.official_rating.as_deref(), Some("PG-13"));
    assert_eq!(
        movie.tagline.as_deref(),
        Some(""),
        "empty elements still set, as in Jellyfin"
    );
    assert_eq!(movie.run_time_ticks, Some(125 * 600_000_000));
    assert_eq!(movie.dates.production_year, Some(2023));
    assert_eq!(
        movie
            .dates
            .premiere_date
            .map(|date| date.to_rfc3339())
            .as_deref(),
        Some("2023-02-15T00:00:00+00:00")
    );
    assert_eq!(movie.genres, ["Action", "Adventure", "Science Fiction"]);
    assert_eq!(movie.studios, ["Marvel Studios"]);
    assert_eq!(movie.production_locations, None, "<country /> is blank");
    assert_eq!(movie.provider_ids.get("Tmdb"), Some("640146"));
    assert_eq!(movie.provider_ids.get("Imdb"), Some("tt10954600"));
    assert_eq!(
        movie.trailer_urls,
        ["https://www.youtube.com/watch?v=5WfTEZJnv_8"]
    );
    let kinds: Vec<ImageType> = movie.images.iter().map(|image| image.kind).collect();
    assert_eq!(kinds, [ImageType::Primary, ImageType::Backdrop]);
    assert!(
        matches!(&movie.images[1].location, ImageLocation::Remote(url) if url.ends_with("m8JTwHFwX7I7JY5fPe4SjqejWag.jpg"))
    );
}

#[test]
fn radarr_movie_people() {
    let movie = read("radarr-movie.nfo");
    let director = &movie.people[0];
    assert_eq!(
        (director.person.name.as_str(), director.person.kind),
        ("Peyton Reed", PersonKind::Director)
    );
    let actors: Vec<_> = movie
        .people
        .iter()
        .filter(|person| person.person.kind == PersonKind::Actor)
        .collect();
    assert_eq!(actors.len(), 30);
    assert_eq!(
        actors[0].person.role.as_deref(),
        Some("Scott Lang / Ant-Man")
    );
    assert_eq!(actors[1].sort_order, Some(1));
    assert!(actors[0].image_url.is_some(), "actor thumb");
}

#[test]
fn sonarr_show_and_episode() {
    let show = read("sonarr-tvshow.nfo");
    assert_eq!(show.ratings.community_rating, Some(7.7));
    let ids: Vec<(&str, &str)> = show
        .provider_ids
        .iter()
        .map(|entry| (entry.provider.as_str(), entry.id.as_str()))
        .collect();
    assert_eq!(
        ids,
        [
            ("Tvdb", "81178"),
            ("Imdb", "tt1158671"),
            ("Tmdb", "26707"),
            ("TvMaze", "6608")
        ]
    );
    assert_eq!(
        show.dates.end_date.map(|date| date.to_rfc3339()).as_deref(),
        Some("2009-09-24T00:00:00+00:00")
    );
    assert_eq!(show.people[1].person.role.as_deref(), Some("Holo"));
    assert_eq!(show.people[1].sort_order, None, "no <order>");

    let episode = read("sonarr-episode.nfo");
    assert_eq!(episode.names.name.as_deref(), Some("Wolf and Best Clothes"));
    assert_eq!(episode.provider_ids.get("tvdb"), Some("348910"));
    assert_eq!(episode.provider_ids.get("sonarr"), Some("12334"));
    assert_eq!(episode.run_time_ticks, None, "<fileinfo> is ignored");
    assert_eq!(
        episode.images.len(),
        1,
        "a thumb without aspect is the primary image"
    );
    assert_eq!(episode.images[0].kind, ImageType::Primary);
}
