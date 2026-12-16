//! `EpisodeNfo`: an episode's `<name>.nfo` (`EpisodeNfoParser`),
//! including Kodi multi-episode files: several `<episodedetails>` roots
//! with no wrapper.

use foxden_core::dotnet_text;
use foxden_core::ordinal_ignore_case;

use crate::metadata::common_fields;
use crate::metadata::nfo_data::NfoData;
use crate::metadata::xml_tree;
use crate::metadata::xml_tree::XmlElement;

/// An episode NFO.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EpisodeNfo {
    pub common: NfoData,
    pub numbers: EpisodeNumbers,
    /// `<showtitle>`.
    pub series_name: Option<String>,
}

/// Season and episode numbers, and special placement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EpisodeNumbers {
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub episode_end: Option<i32>,
    pub airs_before_episode: Option<i32>,
    pub airs_before_season: Option<i32>,
    pub airs_after_season: Option<i32>,
}

/// Reads an episode NFO. The first root is the episode; each further
/// `<episodedetails>` root extends it: names, original titles and
/// overviews are joined with " / " and the last episode number is the
/// highest one.
#[must_use]
pub fn read_episode(document: &str) -> EpisodeNfo {
    let roots = xml_tree::parse_roots(document);
    let mut roots = roots.iter();
    let Some(first) = roots.next() else {
        return EpisodeNfo::default();
    };
    let mut episode = read_details(first);
    for extra in roots.filter(|root| ordinal_ignore_case::eq(&root.name, "episodedetails")) {
        let extra = read_details(extra);
        let names = &mut episode.common.names;
        join(&mut names.name, extra.common.names.name);
        join(&mut episode.common.overview, extra.common.overview);
        join(&mut names.original_title, extra.common.names.original_title);
        if let Some(number) = extra.numbers.episode {
            let end = episode.numbers.episode_end.unwrap_or(number);
            episode.numbers.episode_end = Some(end.max(number));
        }
    }
    episode
}

/// One `<episodedetails>` element.
fn read_details(root: &XmlElement) -> EpisodeNfo {
    let mut episode = EpisodeNfo::default();
    for child in root.elements() {
        let number = || dotnet_text::parse_int(&child.text());
        let numbers = &mut episode.numbers;
        let target = match child.name.as_str() {
            "season" => &mut numbers.season,
            "episode" => &mut numbers.episode,
            "episodenumberend" => &mut numbers.episode_end,
            "airsbefore_episode" | "displayepisode" => &mut numbers.airs_before_episode,
            "airsafter_season" | "displayafterseason" => &mut numbers.airs_after_season,
            "airsbefore_season" | "displayseason" => &mut numbers.airs_before_season,
            "showtitle" => {
                episode.series_name = Some(child.trimmed_text());
                continue;
            }
            _ => {
                common_fields::apply_common(child, &mut episode.common);
                continue;
            }
        };
        if let Some(value) = number() {
            *target = Some(value);
        }
    }
    episode
}

/// Appends " / extra" for a non-empty `extra`. Jellyfin also prefixes
/// " / " when the first episode has no value and turns a missing value
/// into ""; both are skipped here (ADR 0012).
fn join(field: &mut Option<String>, extra: Option<String>) {
    let Some(extra) = extra.filter(|extra| !extra.is_empty()) else {
        return;
    };
    *field = Some(match field.take().filter(|first| !first.is_empty()) {
        Some(first) => format!("{first} / {extra}"),
        None => extra,
    });
}
