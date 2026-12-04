//! `SeriesNfo`: `tvshow.nfo` (`SeriesNfoParser`, and the season names
//! `SeriesNfoSeasonParser` takes from it).

use jf_core::SeriesStatus;
use jf_core::dotnet_text;
use jf_core::ordinal_ignore_case;

use crate::metadata::common_fields;
use crate::metadata::nfo_data::NfoData;
use crate::metadata::provider_links;
use crate::metadata::provider_links::LinkKind;
use crate::metadata::xml_tree;
use crate::metadata::xml_tree::XmlElement;

/// Day names, Sunday first (.NET `DayOfWeek`).
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
/// Status words Jellyfin maps besides the enum names.
const CONTINUING: [&str; 3] = ["Pilot", "Returning Series", "Returning"];
const ENDED: [&str; 2] = ["Cancelled", "Canceled"];

/// A series NFO.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeriesNfo {
    pub common: NfoData,
    pub status: Option<SeriesStatus>,
    /// Day names; empty for an unknown day.
    pub air_days: Option<Vec<String>>,
    pub air_time: Option<String>,
    /// `<namedseason number="N">`: names for the series' seasons.
    pub named_seasons: Vec<NamedSeason>,
}

/// A season name from `tvshow.nfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedSeason {
    pub number: i32,
    pub name: String,
}

/// Reads a `tvshow.nfo` document; links after the XML (an IMDb, TMDB or
/// TheTVDB URL) give ids that the XML may override.
#[must_use]
pub fn read_series(document: &str) -> SeriesNfo {
    let mut series = SeriesNfo::default();
    let (xml, links) = provider_links::split_trailing_links(document);
    provider_links::parse_links(links, LinkKind::Series, &mut series.common.provider_ids);
    let Some(xml) = xml.filter(|xml| xml.len() > 1) else {
        return series;
    };
    let roots = xml_tree::parse_roots(xml);
    let Some(root) = roots.first() else {
        return series;
    };
    for child in root.elements() {
        apply_series_field(child, &mut series);
    }
    series
}

fn apply_series_field(element: &XmlElement, series: &mut SeriesNfo) {
    match element.name.as_str() {
        "id" => {
            let ids = &mut series.common.provider_ids;
            ids.set("Tmdb", element.attribute("TMDB").unwrap_or_default());
            ids.set("Tvdb", element.attribute("TVDB").unwrap_or_default());
            let content = element.text();
            // The content may be anything (Kodi), so only an IMDb-looking id
            // is taken.
            let imdb = match element.attribute("IMDB").filter(|imdb| !imdb.is_empty()) {
                Some(imdb) => imdb.to_owned(),
                None if content.starts_with("tt") => content,
                None => String::new(),
            };
            ids.set("Imdb", &imdb);
        }
        "airs_dayofweek" => {
            let day = element.text();
            if !day.is_empty() {
                series.air_days = Some(air_days(&day));
            }
        }
        "airs_time" => series.air_time = Some(element.trimmed_text()),
        "status" => {
            let status = element.text();
            if !dotnet_text::is_blank(&status)
                && let Some(parsed) = series_status(&status)
            {
                series.status = Some(parsed);
            }
        }
        "namedseason" => {
            let number = element.attribute("number").and_then(dotnet_text::parse_int);
            let name = element.text();
            if let Some(number) = number.filter(|_| !dotnet_text::is_blank(&name)) {
                series.named_seasons.push(NamedSeason { number, name });
            }
        }
        _ => common_fields::apply_common(element, &mut series.common),
    }
}

/// `TVUtils.GetAirDays`: "Daily", or one day name.
fn air_days(day: &str) -> Vec<String> {
    if ordinal_ignore_case::eq(day, "Daily") {
        return DAYS.iter().map(|day| (*day).to_owned()).collect();
    }
    let day = day.trim();
    DAYS.iter()
        .filter(|name| ordinal_ignore_case::eq(name, day))
        .map(|name| (*name).to_owned())
        .collect()
}

/// `TryParseSeriesStatus`.
fn series_status(status: &str) -> Option<SeriesStatus> {
    let trimmed = status.trim();
    if let Some(known) = SeriesStatus::ALL
        .iter()
        .find(|known| ordinal_ignore_case::eq(known.as_str(), trimmed))
    {
        return Some(*known);
    }
    if CONTINUING
        .iter()
        .any(|word| ordinal_ignore_case::eq(word, status))
    {
        return Some(SeriesStatus::Continuing);
    }
    ENDED
        .iter()
        .any(|word| ordinal_ignore_case::eq(word, status))
        .then_some(SeriesStatus::Ended)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_fields() {
        let series = read_series(
            "<tvshow><id TVDB=\"5\">tt0000007</id><status>Returning Series</status>\
             <airs_dayofweek>daily</airs_dayofweek><namedseason number=\"2\">Second</namedseason>\
             <uniqueid type=\"tvdb\">6</uniqueid></tvshow>\nhttps://www.themoviedb.org/tv/99",
        );
        let ids = &series.common.provider_ids;
        assert_eq!(
            (ids.get("Tvdb"), ids.get("Imdb"), ids.get("Tmdb")),
            (Some("6"), Some("tt0000007"), Some("99"))
        );
        assert_eq!(series.status, Some(SeriesStatus::Continuing));
        assert_eq!(series.air_days.as_ref().map(Vec::len), Some(7));
        assert_eq!(
            series.named_seasons,
            [NamedSeason {
                number: 2,
                name: "Second".to_owned()
            }]
        );
        assert_eq!(
            read_series("<tvshow><status>Hiatus</status></tvshow>").status,
            None
        );
        let plain_id = read_series("<tvshow><id>81178</id></tvshow>");
        assert!(
            plain_id.common.provider_ids.is_empty(),
            "a bare number is no IMDb id"
        );
    }
}
