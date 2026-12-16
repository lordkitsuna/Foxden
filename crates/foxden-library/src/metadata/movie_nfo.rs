//! `MovieNfo`: `movie.nfo` or `<name>.nfo` for movies and music videos
//! (`MovieNfoParser`). DVD folders (`VIDEO_TS.nfo`) are not items here
//! (one video file per item, ADR 0003).

use crate::metadata::common_fields;
use crate::metadata::nfo_data::NfoData;
use crate::metadata::provider_links;
use crate::metadata::provider_links::LinkKind;
use crate::metadata::xml_tree;
use crate::metadata::xml_tree::XmlElement;
use crate::metadata::xml_tree::XmlNode;

/// A movie or music video NFO.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MovieNfo {
    pub common: NfoData,
    /// `<set>`: the collection a movie belongs to.
    pub collection: Option<Collection>,
    /// `<artist>` (music videos).
    pub artists: Vec<String>,
    /// `<album>` (music videos).
    pub album: Option<String>,
}

/// A movie collection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Collection {
    pub name: Option<String>,
    /// The `tmdbcolid` attribute.
    pub tmdb_id: Option<String>,
}

/// Reads a movie NFO; IMDb and TMDB links after the XML give ids that the
/// XML may override.
#[must_use]
pub fn read_movie(document: &str) -> MovieNfo {
    let mut movie = MovieNfo::default();
    let (xml, links) = provider_links::split_trailing_links(document);
    provider_links::parse_links(links, LinkKind::Movie, &mut movie.common.provider_ids);
    let Some(xml) = xml.filter(|xml| xml.len() > 1) else {
        return movie;
    };
    let roots = xml_tree::parse_roots(xml);
    let Some(root) = roots.first() else {
        return movie;
    };
    for child in root.elements() {
        match child.name.as_str() {
            "id" => provider_links::read_kodi_id(child, &mut movie.common.provider_ids),
            "set" => movie.collection = Some(collection(child)),
            "artist" => {
                let artist = child.trimmed_text();
                if !artist.is_empty() {
                    movie.artists.push(artist);
                }
            }
            "album" => {
                let album = child.trimmed_text();
                if !album.is_empty() {
                    movie.album = Some(album);
                }
            }
            _ => common_fields::apply_common(child, &mut movie.common),
        }
    }
    movie
}

/// `<set>`: Kodi's old form is the name as text, the current one a
/// `<name>` element. The first text wins; names are trimmed (Jellyfin
/// keeps the white space, ADR 0012).
fn collection(set: &XmlElement) -> Collection {
    let mut collection = Collection {
        name: None,
        tmdb_id: set
            .attribute("tmdbcolid")
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    };
    for child in &set.children {
        match child {
            XmlNode::Text(text) if !text.trim().is_empty() => {
                collection.name = Some(text.trim().to_owned());
                break;
            }
            XmlNode::Element(element) if element.name == "name" => {
                collection.name = Some(element.trimmed_text());
            }
            _ => {}
        }
    }
    collection
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_ids_and_music_videos() {
        let movie = read_movie(
            "<movie><id>tt0000001</id><set>  Old Style  </set><artist>A</artist><artist> </artist>\
             <album>B</album></movie>\nhttps://www.themoviedb.org/movie/550-fight-club",
        );
        assert_eq!(movie.common.provider_ids.get("Imdb"), Some("tt0000001"));
        assert_eq!(movie.common.provider_ids.get("Tmdb"), Some("550"));
        assert_eq!(
            movie.collection.and_then(|set| set.name).as_deref(),
            Some("Old Style")
        );
        assert_eq!(movie.artists, ["A"]);
        assert_eq!(movie.album.as_deref(), Some("B"));
        let mixed = read_movie("<movie><set>Old<name>New</name></set></movie>");
        assert_eq!(
            mixed.collection.and_then(|set| set.name).as_deref(),
            Some("Old"),
            "the first text wins"
        );
        let link_only = read_movie("https://www.imdb.com/title/tt0137523/");
        assert_eq!(link_only.common.provider_ids.get("Imdb"), Some("tt0137523"));
    }
}
