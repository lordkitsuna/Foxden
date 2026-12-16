//! `FetchWtvInfo`: Windows Media Center recording tags (`WM/...`).

use foxden_core::EmbeddedMetadata;
use foxden_core::Person;
use foxden_core::PersonKind;
use foxden_core::dotnet_date;
use foxden_core::dotnet_text;

use crate::normalizer::merged_tags::MergedTags;
use crate::normalizer::name_split;

/// How much of a description may hold the episode subtitle.
const SUBTITLE_SEARCH_LENGTH: usize = 100;

/// Genres, rating, actors, year and overview from the container's WTV
/// tags.
pub fn apply(tags: &MergedTags, metadata: &mut EmbeddedMetadata) {
    if let Some(genres) = tags
        .get("WM/Genre")
        .filter(|genres| !dotnet_text::is_blank(genres))
    {
        let list = name_split::split_trimmed(genres, name_split::GENRE_DELIMITERS);
        if !list.is_empty() {
            metadata.genres = list;
        }
    }
    if let Some(rating) = tags
        .get("WM/ParentalRating")
        .filter(|rating| !dotnet_text::is_blank(rating))
    {
        metadata.official_rating = Some(rating.to_owned());
    }
    if let Some(credits) = tags
        .get("WM/MediaCredits")
        .filter(|credits| !credits.is_empty())
    {
        let mut people = Vec::new();
        for name in name_split::split_trimmed(credits, name_split::BASIC_DELIMITERS) {
            people.push(Person::new(name, PersonKind::Actor));
        }
        metadata.people = people;
    }
    let year = tags.get("WM/OriginalReleaseTime");
    if let Some(year) = year.and_then(dotnet_text::parse_int) {
        metadata.production_year = Some(year);
    }
    // Jellyfin parses the release year here, so this never set a date;
    // we parse the broadcast time itself (ADR 0012).
    if let Some(date) = tags
        .get("WM/MediaOriginalBroadcastDateTime")
        .and_then(dotnet_date::parse_date_time)
    {
        metadata.premiere_date = Some(date);
    }
    let mut description = tags.get("WM/SubTitleDescription").map(str::to_owned);
    let subtitle_blank = tags.get("WM/SubTitle").is_none_or(dotnet_text::is_blank);
    if let Some(text) = description
        .as_deref()
        .filter(|text| subtitle_blank && !dotnet_text::is_blank(text))
        && text
            .chars()
            .take(SUBTITLE_SEARCH_LENGTH)
            .any(|character| character == ':')
    {
        description = Some(episode_subtitle(text, metadata));
    }
    if let Some(overview) = description.filter(|text| !dotnet_text::is_blank(text)) {
        metadata.overview = Some(overview);
    }
}

/// The part before the first colon of "4/13. Title: description" or
/// "Comment. Title: description", without its numbering; "4/13" sets the
/// episode number.
fn episode_subtitle(description: &str, metadata: &mut EmbeddedMetadata) -> String {
    let subtitle = description.split(':').next().unwrap_or_default();
    if subtitle.contains('/') {
        let mut words = subtitle.split(' ');
        let numbers = words.next().unwrap_or_default().replace('.', "");
        if let Some(number) = numbers.split('/').next().and_then(dotnet_text::parse_int) {
            metadata.index_number = Some(number);
            return words.collect::<Vec<&str>>().join(" ").trim().to_owned();
        }
    }
    match subtitle.split_once('.') {
        Some((_, rest)) => rest.trim().to_owned(),
        None => subtitle.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn apply_tags(pairs: &[(&str, &str)]) -> EmbeddedMetadata {
        let mut map = BTreeMap::new();
        for (key, value) in pairs {
            map.insert((*key).to_owned(), (*value).to_owned());
        }
        let mut metadata = EmbeddedMetadata::default();
        apply(&MergedTags::new(&[&map]), &mut metadata);
        metadata
    }

    #[test]
    fn episode_numbers_and_subtitles() {
        let numbered = apply_tags(&[(
            "WM/SubTitleDescription",
            "4/13. The Doctor's Wife: Science fiction drama.",
        )]);
        assert_eq!(numbered.index_number, Some(4));
        assert_eq!(numbered.overview.as_deref(), Some("The Doctor's Wife"));
        let commented = apply_tags(&[(
            "wm/subtitledescription",
            "CBeebies Bedtime Hour. The Mystery: Animated adventures.",
        )]);
        assert_eq!(commented.overview.as_deref(), Some("The Mystery"));
        let titled = apply_tags(&[("WM/SubTitle", "Set"), ("WM/SubTitleDescription", "A: b")]);
        assert_eq!(
            titled.overview.as_deref(),
            Some("A: b"),
            "kept when a subtitle exists"
        );
    }

    #[test]
    fn genres_rating_year() {
        let metadata = apply_tags(&[
            ("WM/Genre", "Drama; Sci-Fi,Kids"),
            ("WM/ParentalRating", "TV-PG"),
            ("WM/MediaCredits", "Matt Smith;Karen Gillan"),
            ("WM/OriginalReleaseTime", "2011"),
            ("WM/MediaOriginalBroadcastDateTime", "2011-05-14T18:00:00Z"),
        ]);
        assert_eq!(metadata.genres, ["Drama", "Sci-Fi", "Kids"]);
        assert_eq!(metadata.official_rating.as_deref(), Some("TV-PG"));
        let actors: Vec<&str> = metadata
            .people
            .iter()
            .map(|person| person.name.as_str())
            .collect();
        assert_eq!(actors, ["Matt Smith", "Karen Gillan"]);
        assert_eq!(metadata.production_year, Some(2011));
        assert_eq!(
            metadata
                .premiere_date
                .map(|date| date.to_rfc3339())
                .as_deref(),
            Some("2011-05-14T18:00:00+00:00"),
            "the broadcast time (ADR 0012)"
        );
    }
}
