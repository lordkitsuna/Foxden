//! `apply_common`: the NFO elements every item kind reads
//! (`BaseNfoParser.FetchDataFromXmlNode`). Kind-specific readers handle
//! their own elements first and pass the rest here.

use foxden_core::MetadataField;
use foxden_core::MetadataProvider;
use foxden_core::Person;
use foxden_core::PersonKind;
use foxden_core::dotnet_date;
use foxden_core::dotnet_text;
use foxden_core::ordinal_ignore_case;

use crate::metadata::nfo_data::NfoData;
use crate::metadata::nfo_data::NfoPerson;
use crate::metadata::nfo_images;
use crate::metadata::people_list;
use crate::metadata::xml_tree::XmlElement;

/// Ticks in a minute.
const TICKS_PER_MINUTE: i64 = 600_000_000;
/// Kodi's YouTube add-on links, old and current, and the page they play.
const YOUTUBE_PLUGIN_OLD: &str = "plugin://plugin.video.youtube/?action=play_video&videoid=";
const YOUTUBE_PLUGIN: &str = "plugin://plugin.video.youtube/play/?video_id=";
const YOUTUBE_WATCH: &str = "https://www.youtube.com/watch?v=";
/// Element names that hold a provider id besides `<{provider}id>`.
const PROVIDER_ALIASES: [(&str, &str); 4] = [
    ("collectionnumber", "TmdbCollection"),
    ("tmdbcolid", "TmdbCollection"),
    ("tmdbcol", "TmdbCollection"),
    ("imdb_id", "Imdb"),
];

/// Reads one child element of the NFO root into `data`. Play state
/// (`<watched>`, `<playcount>`, `<lastplayed>`) and `<fileinfo>` are
/// ignored: user data is never imported and the probe describes the
/// streams (docs/architecture.md section 1).
pub fn apply_common(element: &XmlElement, data: &mut NfoData) {
    let handled = apply_text(element, data)
        || apply_number_or_date(element, data)
        || apply_list(element, data);
    if handled {
        return;
    }
    match element.name.as_str() {
        "uniqueid" => {
            if let Some(provider) = element
                .attribute("type")
                .filter(|provider| !provider.is_empty())
            {
                let provider = provider_for_element(provider).unwrap_or(provider);
                data.provider_ids.set(provider, &element.text());
            }
        }
        "thumb" => nfo_images::add_thumb(element, nfo_images::Parent::Item, data),
        "fanart" => {
            if let Some(thumb) = element.descendant("thumb") {
                nfo_images::add_thumb(thumb, nfo_images::Parent::Fanart, data);
            }
        }
        name => {
            if let Some(provider) = provider_for_element(name) {
                data.provider_ids.set(provider, &element.text());
            }
        }
    }
}

/// Names, overview and other text fields; whether `element` was one.
fn apply_text(element: &XmlElement, data: &mut NfoData) -> bool {
    let text = || element.trimmed_text();
    match element.name.as_str() {
        "originaltitle" => data.names.original_title = Some(text()),
        "name" | "title" | "localtitle" => data.names.name = Some(text()),
        "sortname" => data.names.sort_name = Some(text()),
        "sorttitle" => data.names.forced_sort_name = Some(text()),
        "biography" | "plot" | "review" => data.overview = Some(text()),
        "language" => data.preferred_language = Some(text()),
        "countrycode" => data.country_code = Some(text()),
        "tagline" => data.tagline = Some(text()),
        "mpaa" => data.ratings.official_rating = Some(text()),
        "customrating" => data.ratings.custom_rating = Some(text()),
        "aspectratio" => set_non_empty(&mut data.aspect_ratio, text()),
        "displayorder" => set_non_empty(&mut data.display_order, text()),
        "lockdata" => data.is_locked = Some(ordinal_ignore_case::eq(&element.text(), "true")),
        "lockedfields" => read_locked_fields(&element.text(), data),
        "trailer" => add_trailer(&text(), data),
        _ => return false,
    }
    true
}

/// Ratings, runtime, year and dates; whether `element` was one.
fn apply_number_or_date(element: &XmlElement, data: &mut NfoData) -> bool {
    match element.name.as_str() {
        "dateadded" => {
            if let Some(date) = dotnet_date::parse_date_time(&element.text()) {
                data.dates.date_added = Some(date);
            }
        }
        "criticrating" => {
            if let Some(rating) = dotnet_text::parse_float(&element.text()) {
                data.ratings.critic_rating = Some(rating);
            }
        }
        "rating" => {
            if let Some(rating) = dotnet_text::parse_decimal(&element.text().replace(',', ".")) {
                data.ratings.community_rating = Some(rating);
            }
        }
        "ratings" => read_ratings(element, data),
        "runtime" => {
            let value = element.text();
            let minutes = dotnet_text::parse_int(value.split(' ').next().unwrap_or_default());
            if let Some(ticks) =
                minutes.and_then(|minutes| i64::from(minutes).checked_mul(TICKS_PER_MINUTE))
            {
                data.run_time_ticks = Some(ticks);
            }
        }
        "year" => {
            if let Some(year) = dotnet_text::parse_int(&element.text()).filter(|year| *year > 1850)
            {
                data.dates.production_year = Some(year);
            }
        }
        "aired" | "formed" | "premiered" | "releasedate" => {
            if let Some(date) = dotnet_date::parse_iso_date(&element.text()) {
                data.dates.premiere_date = Some(date);
                if data.dates.production_year.is_none() {
                    data.dates.production_year = Some(chrono::Datelike::year(&date));
                }
            }
        }
        "enddate" => {
            if let Some(date) = dotnet_date::parse_iso_date(&element.text()) {
                data.dates.end_date = Some(date);
            }
        }
        _ => return false,
    }
    true
}

/// Studios, genres, tags, countries and people; whether `element` was one.
fn apply_list(element: &XmlElement, data: &mut NfoData) -> bool {
    match element.name.as_str() {
        "studio" => add_distinct(&mut data.studios, element.trimmed_text()),
        "style" | "tag" => add_distinct(&mut data.tags, element.trimmed_text()),
        "genre" => {
            for genre in split_trimmed(&element.text(), '/') {
                add_distinct(&mut data.genres, genre);
            }
        }
        "country" => {
            let value = element.text();
            if !dotnet_text::is_blank(&value) {
                data.production_locations = Some(split_trimmed(&value, '/'));
            }
        }
        "director" => add_named(element, PersonKind::Director, data),
        "writer" => add_named(element, PersonKind::Writer, data),
        "credits" => {
            for name in split_trimmed(&element.text(), '/') {
                people_list::add_person(&mut data.people, credit(name, PersonKind::Writer));
            }
        }
        "actor" => {
            if let Some(actor) = actor(element) {
                people_list::add_person(&mut data.people, actor);
            }
        }
        _ => return false,
    }
    true
}

/// The provider whose id an element named `name` holds: `<tvdbid>`,
/// `<imdb_id>`... (Jellyfin asks the providers registered for the item
/// kind; this knows all built-in ones.)
fn provider_for_element(name: &str) -> Option<&'static str> {
    for provider in MetadataProvider::ALL {
        let provider = provider.as_str();
        let matches = name.len() == provider.len() + 2
            && name
                .get(..provider.len())
                .is_some_and(|head| ordinal_ignore_case::eq(head, provider))
            && name
                .get(provider.len()..)
                .is_some_and(|tail| ordinal_ignore_case::eq(tail, "id"));
        if matches && provider != MetadataProvider::Custom.as_str() {
            return Some(provider);
        }
    }
    if ordinal_ignore_case::eq(name, "Zap2ItId") {
        return Some("Zap2It");
    }
    PROVIDER_ALIASES
        .iter()
        .find(|(alias, _)| ordinal_ignore_case::eq(alias, name))
        .map(|(_, provider)| *provider)
}

/// `<ratings><rating name="..."><value>`: Rotten Tomatoes critic scores
/// (not audience or average) are critic ratings, the rest community.
fn read_ratings(element: &XmlElement, data: &mut NfoData) {
    for rating in element.elements().filter(|child| child.name == "rating") {
        let name = rating.attribute("name");
        for value in rating.elements().filter(|child| child.name == "value") {
            let Some(score) = dotnet_text::parse_decimal(&value.text()) else {
                continue;
            };
            let contains =
                |needle: &str| name.is_some_and(|name| name.to_lowercase().contains(needle));
            if contains("tomato") && !contains("audience") {
                if !contains("avg") {
                    data.ratings.critic_rating = Some(score);
                }
            } else {
                data.ratings.community_rating = Some(score);
            }
        }
    }
}

/// `Field1|Field2`, names matched ignoring case; unknown names dropped.
fn read_locked_fields(value: &str, data: &mut NfoData) {
    if dotnet_text::is_blank(value) {
        return;
    }
    let mut fields = Vec::new();
    for name in value.split('|') {
        let name = name.trim();
        if let Some(field) = MetadataField::ALL
            .iter()
            .find(|field| ordinal_ignore_case::eq(field.as_str(), name))
        {
            fields.push(*field);
        }
    }
    data.locked_fields = Some(fields);
}

/// `<director>` / `<writer>`: names separated by `|` or `;`, else commas.
fn add_named(element: &XmlElement, kind: PersonKind, data: &mut NfoData) {
    for name in string_array(&element.text()) {
        people_list::add_person(&mut data.people, credit(name, kind));
    }
}

/// `GetStringArray`.
fn string_array(value: &str) -> Vec<String> {
    let separators: &[char] = if value.contains(['|', ';']) {
        &['|', ';']
    } else {
        &[',']
    };
    let mut parts = Vec::new();
    for part in value.trim().trim_matches(separators).split(separators) {
        if !dotnet_text::is_blank(part) {
            parts.push(part.trim().to_owned());
        }
    }
    parts
}

fn credit(name: String, kind: PersonKind) -> NfoPerson {
    NfoPerson {
        person: Person::new(name, kind),
        sort_order: None,
        image_url: None,
    }
}

/// `GetPersonFromXmlNode`: an `<actor>` with a name.
fn actor(element: &XmlElement) -> Option<NfoPerson> {
    let mut name = String::new();
    let mut kind = PersonKind::Actor;
    let mut role = String::new();
    let mut sort_order = None;
    let mut image_url = None;
    for child in element.elements() {
        match child.name.as_str() {
            "name" | "Name" => name = child.trimmed_text(),
            "role" | "Role" => role = child.trimmed_text(),
            // A failed `Enum.TryParse` leaves the default, Unknown.
            "type" | "Type" => kind = person_kind(&child.text()).unwrap_or(PersonKind::Unknown),
            "order" | "sortorder" | "SortOrder" => {
                if let Some(order) = dotnet_text::parse_int(&child.text()) {
                    sort_order = Some(order);
                }
            }
            "thumb" => image_url = Some(child.trimmed_text()),
            _ => {}
        }
    }
    if dotnet_text::is_blank(&name) {
        return None;
    }
    Some(NfoPerson {
        person: Person {
            name,
            kind,
            role: Some(role),
        },
        sort_order,
        image_url,
    })
}

/// `Enum.TryParse<PersonKind>(text, ignoreCase: true)` for names.
fn person_kind(text: &str) -> Option<PersonKind> {
    let text = text.trim();
    PersonKind::ALL
        .iter()
        .copied()
        .find(|kind| ordinal_ignore_case::eq(kind.as_str(), text))
}

/// Kodi YouTube add-on links become YouTube watch URLs; other trailers
/// are ignored.
fn add_trailer(trailer: &str, data: &mut NfoData) {
    for prefix in [YOUTUBE_PLUGIN_OLD, YOUTUBE_PLUGIN] {
        if trailer
            .get(..prefix.len())
            .is_some_and(|head| ordinal_ignore_case::eq(head, prefix))
        {
            let url = ordinal_ignore_case::replace(trailer, prefix, YOUTUBE_WATCH);
            if !data
                .trailer_urls
                .iter()
                .any(|known| ordinal_ignore_case::eq(known, &url))
            {
                data.trailer_urls.push(url);
            }
            return;
        }
    }
}

fn split_trimmed(value: &str, separator: char) -> Vec<String> {
    let mut parts = Vec::new();
    for part in value.split(separator) {
        let part = part.trim();
        if !dotnet_text::is_blank(part) {
            parts.push(part.to_owned());
        }
    }
    parts
}

/// Adds a non-empty `value` unless the list has it ignoring case.
fn add_distinct(list: &mut Vec<String>, value: String) {
    if !value.is_empty()
        && !list
            .iter()
            .any(|known| ordinal_ignore_case::eq(known, &value))
    {
        list.push(value);
    }
}

fn set_non_empty(field: &mut Option<String>, value: String) {
    if !value.is_empty() {
        *field = Some(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::xml_tree;

    fn read(body: &str) -> NfoData {
        let roots = xml_tree::parse_roots(&format!("<movie>{body}</movie>"));
        let mut data = NfoData::default();
        for child in roots[0].elements() {
            apply_common(child, &mut data);
        }
        data
    }

    fn people(data: &NfoData) -> Vec<(&str, PersonKind)> {
        data.people
            .iter()
            .map(|entry| (entry.person.name.as_str(), entry.person.kind))
            .collect()
    }

    #[test]
    fn credits_and_people() {
        let data = read(
            "<director>A | B;</director><writer>Smith, John</writer><credits>C / D</credits>\
             <actor><name>E</name><type>nonsense</type></actor><actor/>",
        );
        assert_eq!(
            people(&data),
            [
                ("A", PersonKind::Director),
                ("B", PersonKind::Director),
                ("Smith", PersonKind::Writer),
                ("John", PersonKind::Writer),
                ("C", PersonKind::Writer),
                ("D", PersonKind::Writer),
                ("E", PersonKind::Unknown),
            ]
        );
    }

    #[test]
    fn flags_ids_and_trailers() {
        let data = read(
            "<lockedfields>Name| genres |Bogus</lockedfields><lockdata>TRUE</lockdata>\
             <criticrating> 1,250.5 </criticrating><year>1850</year><tvdbid>5</tvdbid><imdb_id>tt1</imdb_id>\
             <trailer>plugin://plugin.video.youtube/?action=play_video&amp;videoid=abc</trailer>\
             <trailer>https://example.com/t.mp4</trailer><runtime>90 min</runtime><country>US / UK /</country>",
        );
        assert_eq!(
            data.locked_fields,
            Some(vec![MetadataField::Name, MetadataField::Genres])
        );
        assert_eq!(data.is_locked, Some(true));
        assert_eq!(data.ratings.critic_rating, Some(1250.5));
        assert_eq!(
            data.dates.production_year, None,
            "1850 and before are ignored"
        );
        assert_eq!(data.provider_ids.get("Tvdb"), Some("5"));
        assert_eq!(data.provider_ids.get("Imdb"), Some("tt1"));
        assert_eq!(data.trailer_urls, ["https://www.youtube.com/watch?v=abc"]);
        assert_eq!(data.run_time_ticks, Some(90 * TICKS_PER_MINUTE));
        assert_eq!(
            data.production_locations,
            Some(vec!["US".to_owned(), "UK".to_owned()])
        );
    }

    #[test]
    fn rating_sources() {
        let data = read(
            "<ratings><rating name=\"tomatometerallcritics\"><value>91</value></rating>\
             <rating name=\"tomatometeravgcritics\"><value>8.1</value></rating>\
             <rating name=\"imdb\"><value>7,5</value></rating></ratings>",
        );
        assert_eq!(
            data.ratings.critic_rating,
            Some(91.0),
            "average scores are skipped"
        );
        assert_eq!(
            data.ratings.community_rating, None,
            "\"7,5\" is not a decimal here"
        );
        let audience = read(
            "<ratings><rating name=\"TomatoMeterAudience\"><value>80</value></rating></ratings>",
        );
        assert_eq!(audience.ratings.community_rating, Some(80.0));
        assert_eq!(audience.ratings.critic_rating, None);
    }
}
