//! Provider ids in free text after an NFO's XML (`ProviderIdParsers` and
//! `ParseProviderLinks`): Kodi allows a bare IMDb or TheTVDB URL there.

use foxden_core::ProviderIds;

use crate::metadata::xml_tree::XmlElement;

/// Digits an IMDb id has after "tt".
const IMDB_MIN_DIGITS: usize = 7;
const IMDB_MAX_DIGITS: usize = 8;

/// Which links an item kind takes besides IMDb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Movie,
    Series,
}

/// `ParseProviderLinks`: sets the ids found in `text`.
pub fn parse_links(text: &str, kind: LinkKind, ids: &mut ProviderIds) {
    if let Some(imdb) = find_imdb_id(text) {
        ids.set("Imdb", imdb);
    }
    match kind {
        LinkKind::Movie => {
            if let Some(tmdb) = find_id_after(text, "themoviedb.org/movie/") {
                ids.set("Tmdb", tmdb);
            }
        }
        LinkKind::Series => {
            if let Some(tmdb) = find_id_after(text, "themoviedb.org/tv/") {
                ids.set("Tmdb", tmdb);
            }
            if let Some(tvdb) = find_id_after(text, "thetvdb.com/?tab=series&id=") {
                ids.set("Tvdb", tvdb);
            }
        }
    }
}

/// `TryFindImdbId`: "tt" and seven or eight digits; like Jellyfin, a
/// longer run is cut to its first eight digits.
#[must_use]
pub fn find_imdb_id(text: &str) -> Option<&str> {
    let mut rest = text;
    while rest.len() >= 2 + IMDB_MIN_DIGITS {
        let start = rest.find("tt")?;
        rest = &rest[start..];
        let limit = rest.len().min(IMDB_MAX_DIGITS + 2);
        let mut end = 2;
        while end < limit && rest.as_bytes()[end].is_ascii_digit() {
            end += 1;
        }
        if end >= IMDB_MIN_DIGITS + 2 {
            return Some(&rest[..end]);
        }
        rest = &rest[end..];
    }
    None
}

/// `TryFindProviderId`: the digits right after `marker`.
fn find_id_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let after = &text[text.find(marker)? + marker.len()..];
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0).then(|| &after[..digits])
}

/// `<id>` in movie and series NFOs: TMDB, TVDB and IMDB attributes, and
/// content only when it looks like an IMDb id (Kodi allows anything).
pub fn read_kodi_id(element: &XmlElement, ids: &mut ProviderIds) {
    ids.set("Tmdb", element.attribute("TMDB").unwrap_or_default());
    ids.set("Tvdb", element.attribute("TVDB").unwrap_or_default());
    let content = element.text();
    let imdb = match element.attribute("IMDB").filter(|imdb| !imdb.is_empty()) {
        Some(imdb) => imdb.to_owned(),
        None if content.starts_with("tt") => content,
        None => String::new(),
    };
    ids.set("Imdb", &imdb);
}

/// The XML part of an NFO that may end in links, and the text after its
/// last end tag (from that tag's `>`). Without an end tag there is no XML.
#[must_use]
pub fn split_trailing_links(document: &str) -> (Option<&str>, &str) {
    let Some(last_end_tag) = document.rfind("</") else {
        return (None, document);
    };
    let Some(close) = document[last_end_tag..]
        .find('>')
        .map(|offset| last_end_tag + offset)
    else {
        return (None, document);
    };
    (Some(&document[..=close]), &document[close..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imdb_ids() {
        assert_eq!(
            find_imdb_id("https://www.imdb.com/title/tt1158671/"),
            Some("tt1158671")
        );
        assert_eq!(find_imdb_id("tt12345678"), Some("tt12345678"));
        assert_eq!(
            find_imdb_id("tt123456789"),
            Some("tt12345678"),
            "cut like Jellyfin"
        );
        assert_eq!(find_imdb_id("tt123 and tt7654321"), Some("tt7654321"));
        assert_eq!(find_imdb_id("tt12"), None);
    }

    #[test]
    fn links_after_the_xml() {
        let document =
            "<tvshow><title>A</title></tvshow>\nhttps://thetvdb.com/?tab=series&id=81178";
        let (xml, links) = split_trailing_links(document);
        assert_eq!(xml, Some("<tvshow><title>A</title></tvshow>"));
        let mut ids = ProviderIds::default();
        parse_links(links, LinkKind::Series, &mut ids);
        assert_eq!(ids.get("Tvdb"), Some("81178"));
        assert_eq!(
            split_trailing_links("https://imdb.com/title/tt0000001"),
            (None, "https://imdb.com/title/tt0000001")
        );
    }
}
