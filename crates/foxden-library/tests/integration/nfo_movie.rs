//! The Radarr movie NFO (`testdata/nfo/radarr-movie.nfo`).

use std::fs;
use std::path::PathBuf;

use foxden_library::metadata;

#[test]
fn radarr_movie_with_collection() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/nfo/radarr-movie.nfo");
    let movie = metadata::read_movie(&fs::read_to_string(path).expect("fixture exists"));
    let collection = movie.collection.expect("<set>");
    assert_eq!(collection.name.as_deref(), Some("Ant-Man Collection"));
    assert_eq!(collection.tmdb_id.as_deref(), Some("422834"));
    let ids = &movie.common.provider_ids;
    assert_eq!(
        ids.get("Tmdb"),
        Some("640146"),
        "<id>640146</id> is not taken, the uniqueid is"
    );
    assert_eq!(ids.get("Imdb"), Some("tt10954600"));
    assert_eq!(
        movie.common.names.name.as_deref(),
        Some("Ant-Man and the Wasp: Quantumania")
    );
    assert!(
        movie.artists.is_empty() && movie.album.is_none(),
        "not a music video"
    );
}
