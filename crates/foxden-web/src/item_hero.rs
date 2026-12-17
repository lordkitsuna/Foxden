//! `ItemHero`: the top of an item's page: its backdrop faded into the
//! page, the poster (an episode's still), the logo or name, for seasons
//! and episodes the series (and season) they belong to as links
//! (jellyfin-web's `renderName`), the original title, the facts line
//! (jellyfin-web's primary media info) and the action buttons.

use chrono::DateTime;
use chrono::Datelike;
use chrono::Utc;
use foxden_model::JfDateTime;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::card_picture::PictureSizes;
use crate::item_actions::ActionState;
use crate::item_actions::ItemActions;
use crate::item_details::NamedLink;
use crate::item_image;
use crate::item_image::CardImage;
use crate::item_name;
use crate::item_name::ParentInfo;
use crate::spoiler_protection::SpoilerProtection;
use crate::translations::Translations;

const TICKS_PER_MINUTE: i64 = 600_000_000;
/// Logos are drawn at most this wide (CSS pixels, twice for sharpness).
const LOGO_WIDTHS: PictureSizes = PictureSizes {
    widths: &[300, 450, 600, 900],
    sizes: "min(420px, 80vw)",
};

/// One fact of the facts line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Fact {
    Plain(String),
    /// The parental rating, drawn boxed.
    Rating(String),
    /// The community rating, with a star.
    Stars(String),
    /// The critic rating in percent: fresh at 60 and above.
    Critics {
        percent: String,
        fresh: bool,
    },
}

/// The hero of `item`'s page, with `actions` below the facts; without
/// the backdrop when the user turned the banner off (`no_banner`).
#[component]
pub fn ItemHero(
    item: BaseItemDto,
    actions: ActionState,
    #[prop(optional)] no_banner: bool,
) -> impl IntoView {
    let text = expect_context::<Translations>();
    let is_episode = item.r#type == BaseItemKind::Episode;
    let spoilers = SpoilerProtection::current();
    let still = spoilers.image(
        &item,
        is_episode.then(|| item_image::own_primary(&item)).flatten(),
    );
    let poster = spoilers.image(
        &item,
        still
            .is_none()
            .then(|| item_image::portrait(&item))
            .flatten(),
    );
    let backdrop = spoilers.image(
        &item,
        (!no_banner).then(|| item_image::backdrop(&item)).flatten(),
    );
    let logo = item_image::logo(&item);
    let facts = facts(&item, text);
    let name = name_block(&item, logo, text);
    view! {
        <section class="hero">
            {backdrop.map(|image| {
                view! { <CardPicture image=image size=card_picture::BACKDROP loading=Loading::Eager class="backdrop"/> }
            })}
            <div class="hero-body">
                {poster.map(|image| {
                    view! { <CardPicture image=image size=card_picture::HERO_POSTER loading=Loading::Eager class="poster"/> }
                })}
                {still.map(|image| {
                    view! { <CardPicture image=image size=card_picture::WIDE loading=Loading::Eager class="poster still"/> }
                })}
                <div class="hero-text">
                    {name}
                    <div class="facts-line">
                        {facts.into_iter().map(fact_view).collect_view()}
                    </div>
                    <ItemActions state=actions/>
                </div>
            </div>
        </section>
    }
}

/// The name part: for seasons and episodes the series (its logo, if it
/// has one) and the season as links above the name; otherwise the logo
/// or the name; the original title where it differs.
fn name_block(
    item: &BaseItemDto,
    logo: Option<CardImage>,
    text: Translations,
) -> impl IntoView + use<> {
    let name = item_name::display_name(item, ParentInfo::Omit, text);
    let original_title = item
        .original_title
        .clone()
        .filter(|original| !original.is_empty() && original != &name);
    let series = item
        .series_id
        .filter(|_| matches!(item.r#type, BaseItemKind::Season | BaseItemKind::Episode));
    let (parent_line, title) = match (series, logo) {
        (Some(series), logo) => {
            let series_name = item.series_name.clone().unwrap_or_default();
            let parent = view! {
                <a class="parent-name" href=format!("web/item/{series}")>
                    {match logo {
                        Some(logo) => logo_image(logo, series_name).into_any(),
                        None => view! { <span>{series_name}</span> }.into_any(),
                    }}
                </a>
            };
            (Some(parent), view! { <h1>{name}</h1> }.into_any())
        }
        (None, Some(logo)) => (
            None,
            view! { <h1 class="logo-title">{logo_image(logo, name)}</h1> }.into_any(),
        ),
        (None, None) => (None, view! { <h1>{name}</h1> }.into_any()),
    };
    let is_episode = item.r#type == BaseItemKind::Episode;
    let season = item.season_id.filter(|_| is_episode).map(|season| {
        let label = item.season_name.clone().unwrap_or_default();
        view! { <a class="season-name" href=format!("web/item/{season}")>{label}</a> }
    });
    view! {
        {parent_line}
        {season}
        {title}
        {original_title.map(|original| view! { <p class="original-title">{original}</p> })}
        {music_line(item)}
    }
}

/// The most album artists named (jellyfin-web's `getArtistLinksHtml`).
const MAX_ARTISTS: usize = 10;

/// Under an album's or track's name: its album artists as links, and a
/// track's album (jellyfin-web's `renderName` for music).
fn music_line(item: &BaseItemDto) -> Option<impl IntoView + use<>> {
    let mut links: Vec<NamedLink> = Vec::new();
    for artist in item.album_artists.iter().flatten().take(MAX_ARTISTS) {
        links.push(NamedLink {
            name: artist.name.clone().unwrap_or_default(),
            href: format!("web/item/{}", artist.id),
        });
    }
    let album = item
        .album_id
        .filter(|_| item.r#type == BaseItemKind::Audio)
        .map(|album| NamedLink {
            name: item.album.clone().unwrap_or_default(),
            href: format!("web/item/{album}"),
        });
    if links.is_empty() && album.is_none() {
        return None;
    }
    let count = links.len();
    let artists = links
        .into_iter()
        .enumerate()
        .map(|(index, link)| {
            let separator = (index + 1 < count).then_some(" / ");
            view! { <a href=link.href>{link.name}</a>{separator} }
        })
        .collect_view();
    let album = album.map(|album| view! { " · " <a href=album.href>{album.name}</a> });
    Some(view! { <p class="music-line">{artists}{album}</p> })
}

/// A logo standing for `name`.
fn logo_image(logo: CardImage, name: String) -> impl IntoView {
    view! {
        <img class="logo" src=logo.src(600) srcset=logo.srcset(LOGO_WIDTHS.widths) sizes=LOGO_WIDTHS.sizes alt=name/>
    }
}

fn fact_view(fact: Fact) -> AnyView {
    match fact {
        Fact::Plain(text) => view! { <span>{text}</span> }.into_any(),
        Fact::Rating(rating) => view! { <span class="rating-box">{rating}</span> }.into_any(),
        Fact::Stars(rating) => view! { <span class="stars">"★ "{rating}</span> }.into_any(),
        Fact::Critics { percent, fresh } => {
            let class = if fresh {
                "critics fresh"
            } else {
                "critics rotten"
            };
            view! { <span class=class>{percent}</span> }.into_any()
        }
    }
}

/// The facts jellyfin-web's `fillPrimaryMediaInfo` shows for videos: the
/// year (episodes: the air date), the run time, the parental rating and
/// the community and critic ratings.
fn facts(item: &BaseItemDto, text: Translations) -> Vec<Fact> {
    if item.r#type == BaseItemKind::Person {
        return person_facts(item, text, Utc::now());
    }
    let mut facts = Vec::new();
    // An album's track count (`fillPrimaryMediaInfo`'s "x songs").
    if item.r#type == BaseItemKind::MusicAlbum
        && let Some(count) = item.child_count.filter(|count| *count > 0)
    {
        facts.push(Fact::Plain(
            text.format("ValueSongCount", &count.to_string()),
        ));
    }
    let year = item
        .production_year
        .or_else(|| item.premiere_date.map(|date| date.into_datetime().year()));
    facts.extend(year.map(|year| Fact::Plain(year.to_string())));
    facts.extend(
        item.run_time_ticks
            .map(|ticks| Fact::Plain(display_duration(ticks))),
    );
    facts.extend(
        item.official_rating
            .clone()
            .filter(|rating| !rating.is_empty())
            .map(Fact::Rating),
    );
    facts.extend(
        item.community_rating
            .map(|rating| Fact::Stars(format!("{rating:.1}"))),
    );
    facts.extend(item.critic_rating.map(|rating| Fact::Critics {
        percent: format!("{rating:.0}%"),
        fresh: rating >= 60.0,
    }));
    facts
}

/// A person's birth, death and birthplace (jellyfin-web's
/// `reloadFromItem`): the age with the birth while alive, with the death
/// otherwise; dates as `YYYY-MM-DD` (jellyfin-web uses the browser's
/// locale, which the server does not know).
fn person_facts(item: &BaseItemDto, text: Translations, now: DateTime<Utc>) -> Vec<Fact> {
    let mut facts = Vec::new();
    let born = item.premiere_date.map(JfDateTime::into_datetime);
    let died = item.end_date.map(JfDateTime::into_datetime);
    if let Some(born) = born {
        let mut line = text.format("BirthDateValue", &born.format("%Y-%m-%d").to_string());
        if died.is_none() {
            line = format!(
                "{line} {}",
                text.format("AgeValue", &years_between(born, now).to_string())
            );
        }
        facts.push(Fact::Plain(line));
    }
    if let Some(died) = died {
        let mut line = text.format("DeathDateValue", &died.format("%Y-%m-%d").to_string());
        if let Some(born) = born {
            line = format!(
                "{line} {}",
                text.format("AgeValue", &years_between(born, died).to_string())
            );
        }
        facts.push(Fact::Plain(line));
    }
    if let Some(place) = item.production_locations.iter().flatten().next() {
        facts.push(Fact::Plain(text.format("BirthPlaceValue", place)));
    }
    facts
}

/// Whole years from `start` to `end`.
fn years_between(start: DateTime<Utc>, end: DateTime<Utc>) -> i32 {
    let mut years = end.year() - start.year();
    if (end.month(), end.day()) < (start.month(), start.day()) {
        years -= 1;
    }
    years
}

/// jellyfin-web's `getDisplayDuration`: "2h 28m", at least "1m".
pub fn display_duration(ticks: i64) -> String {
    let rounded = (ticks + TICKS_PER_MINUTE / 2) / TICKS_PER_MINUTE;
    let minutes = rounded.max(1);
    let hours = minutes / 60;
    if hours > 0 {
        format!("{hours}h {}m", minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_show_their_life() {
        use chrono::TimeZone;

        let date = |year, month, day| {
            Utc.with_ymd_and_hms(year, month, day, 0, 0, 0)
                .single()
                .expect("a date")
        };
        let text = Translations::choose(None, None);
        let mut person = BaseItemDto {
            r#type: BaseItemKind::Person,
            premiere_date: Some(JfDateTime::from_datetime(date(1950, 6, 2))),
            production_locations: Some(vec!["Lyon".to_owned()]),
            ..BaseItemDto::default()
        };
        let lines =
            |person: &BaseItemDto| -> Vec<Fact> { person_facts(person, text, date(2026, 6, 1)) };
        assert_eq!(
            lines(&person),
            [
                Fact::Plain("Born: 1950-06-02 (75 years old)".to_owned()),
                Fact::Plain("Birth place: Lyon".to_owned()),
            ]
        );
        person.end_date = Some(JfDateTime::from_datetime(date(2020, 6, 2)));
        assert_eq!(
            lines(&person)[..2],
            [
                Fact::Plain("Born: 1950-06-02".to_owned()),
                Fact::Plain("Died: 2020-06-02 (70 years old)".to_owned()),
            ]
        );
    }

    #[test]
    fn durations_read_like_jellyfin_web() {
        assert_eq!(display_duration(0), "1m");
        assert_eq!(display_duration(45 * TICKS_PER_MINUTE), "45m");
        assert_eq!(display_duration(148 * TICKS_PER_MINUTE + 1), "2h 28m");
        assert_eq!(display_duration(60 * TICKS_PER_MINUTE), "1h 0m");
    }
}
