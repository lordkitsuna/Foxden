//! `ItemHero`: the top of an item's page: its backdrop faded into the
//! page, the poster, the logo or name, the original title, the facts line
//! (jellyfin-web's primary media info) and the action buttons.

use jf_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::card_picture::PictureSizes;
use crate::item_actions::ActionState;
use crate::item_actions::ItemActions;
use crate::item_image;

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

/// The hero of `item`'s page, with `actions` below the facts.
#[component]
pub fn ItemHero(item: BaseItemDto, actions: ActionState) -> impl IntoView {
    let poster = item_image::portrait(&item);
    let backdrop = item_image::backdrop(&item);
    let logo = item_image::logo(&item);
    let name = item.name.clone().unwrap_or_default();
    let original_title = item
        .original_title
        .clone()
        .filter(|original| !original.is_empty() && original != &name);
    let facts = facts(&item);
    let title = match logo {
        Some(logo) => view! {
            <h1 class="logo-title">
                <img class="logo" src=logo.src(600) srcset=logo.srcset(LOGO_WIDTHS.widths) sizes=LOGO_WIDTHS.sizes alt=name/>
            </h1>
        }
        .into_any(),
        None => view! { <h1>{name}</h1> }.into_any(),
    };
    view! {
        <section class="hero">
            {backdrop.map(|image| {
                view! { <CardPicture image=image size=card_picture::BACKDROP loading=Loading::Eager class="backdrop"/> }
            })}
            <div class="hero-body">
                {poster.map(|image| {
                    view! { <CardPicture image=image size=card_picture::HERO_POSTER loading=Loading::Eager class="poster"/> }
                })}
                <div class="hero-text">
                    {title}
                    {original_title.map(|original| view! { <p class="original-title">{original}</p> })}
                    <div class="facts-line">
                        {facts.into_iter().map(fact_view).collect_view()}
                    </div>
                    <ItemActions state=actions/>
                </div>
            </div>
        </section>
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
fn facts(item: &BaseItemDto) -> Vec<Fact> {
    let mut facts = Vec::new();
    let year = item.production_year.or_else(|| {
        item.premiere_date
            .map(|date| chrono::Datelike::year(&date.into_datetime()))
    });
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

/// jellyfin-web's `getDisplayDuration`: "2h 28m", at least "1m".
fn display_duration(ticks: i64) -> String {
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
    fn durations_read_like_jellyfin_web() {
        assert_eq!(display_duration(0), "1m");
        assert_eq!(display_duration(45 * TICKS_PER_MINUTE), "45m");
        assert_eq!(display_duration(148 * TICKS_PER_MINUTE + 1), "2h 28m");
        assert_eq!(display_duration(60 * TICKS_PER_MINUTE), "1h 0m");
    }
}
