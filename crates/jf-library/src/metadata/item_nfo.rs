//! `read_item_nfo`: NFOs that only have the common elements, such as
//! `artist.nfo` and `album.nfo` (Jellyfin reads them with the plain
//! `BaseNfoParser`). MusicBrainz ids come from `<musicbrainzartistid>`,
//! `<musicbrainzalbumid>` and the like.

use crate::metadata::common_fields;
use crate::metadata::nfo_data::NfoData;
use crate::metadata::xml_tree;

/// Reads an NFO with only the shared elements.
#[must_use]
pub fn read_item_nfo(document: &str) -> NfoData {
    let mut data = NfoData::default();
    if let Some(root) = xml_tree::parse_roots(document).first() {
        for child in root.elements() {
            common_fields::apply_common(child, &mut data);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_nfo() {
        let album = read_item_nfo(
            "<album><title>Abbey Road</title><musicbrainzalbumid>abc</musicbrainzalbumid>\
             <MusicBrainzReleaseGroupId>def</MusicBrainzReleaseGroupId><year>1969</year>\
             <review>Last recorded.</review></album>",
        );
        assert_eq!(album.names.name.as_deref(), Some("Abbey Road"));
        assert_eq!(album.provider_ids.get("MusicBrainzAlbum"), Some("abc"));
        assert_eq!(
            album.provider_ids.get("MusicBrainzReleaseGroup"),
            Some("def")
        );
        assert_eq!(album.dates.production_year, Some(1969));
        assert_eq!(album.overview.as_deref(), Some("Last recorded."));
        let artist = read_item_nfo(
            "<artist><name>X</name><formed>1960-08-01</formed><musicbrainzartistid>m</musicbrainzartistid></artist>",
        );
        assert_eq!(artist.provider_ids.get("MusicBrainzArtist"), Some("m"));
        assert!(
            artist.dates.premiere_date.is_some(),
            "<formed> is the premiere date"
        );
    }
}
