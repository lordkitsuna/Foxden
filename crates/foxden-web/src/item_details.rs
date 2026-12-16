//! `ItemDetails`: the text below an item's hero: tagline, overview, the
//! genres, directors, writers and studios as links, tags and external
//! links (jellyfin-web's `renderDetails`).

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::PersonKind;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::episode_credits::EpisodeCredits;
use crate::icon::Icon;
use crate::icon::IconName;
use crate::spoiler_protection::SpoilerProtection;
use crate::translations::Translations;

/// A named link to another page of the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedLink {
    pub name: String,
    pub href: String,
}

/// One row of the details list: a label and its links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailRow {
    pub label: &'static str,
    pub links: Vec<NamedLink>,
}

impl DetailRow {
    /// A row labelled `singular` or `plural` by the number of `links`.
    pub fn new(singular: &'static str, plural: &'static str, links: Vec<NamedLink>) -> Self {
        let label = if links.len() > 1 { plural } else { singular };
        Self { label, links }
    }
}

/// The detail rows of `item`: genres, directors, writers and studios,
/// without studios for collections and playlists (their lists can be
/// long). A series or season without directors or writers of its own
/// lists those of its episodes (`credits`).
pub fn detail_rows(item: &BaseItemDto, credits: Option<&EpisodeCredits>) -> Vec<DetailRow> {
    let mut genres = Vec::new();
    for genre in item.genre_items.iter().flatten() {
        genres.push(NamedLink {
            name: genre.name.clone().unwrap_or_default(),
            href: format!("web/item/{}", genre.id),
        });
    }
    let mut studios = Vec::new();
    if !matches!(item.r#type, BaseItemKind::BoxSet | BaseItemKind::Playlist) {
        for studio in item.studios.iter().flatten() {
            studios.push(NamedLink {
                name: studio.name.clone().unwrap_or_default(),
                href: format!("web/item/{}", studio.id),
            });
        }
    }
    let mut directors = people_links(item, PersonKind::Director);
    let mut writers = people_links(item, PersonKind::Writer);
    if let Some(credits) = credits {
        if directors.is_empty() {
            directors.clone_from(&credits.directors);
        }
        if writers.is_empty() {
            writers.clone_from(&credits.writers);
        }
    }
    let rows = [
        DetailRow::new("Genre", "Genres", genres),
        DetailRow::new("Director", "Directors", directors),
        DetailRow::new("Writer", "Writers", writers),
        DetailRow::new("Studio", "Studios", studios),
    ];
    rows.into_iter()
        .filter(|row| !row.links.is_empty())
        .collect()
}

/// Links to the people credited on `item` as `kind`.
fn people_links(item: &BaseItemDto, kind: PersonKind) -> Vec<NamedLink> {
    let mut links = Vec::new();
    for person in item.people.iter().flatten() {
        if person.r#type == kind {
            links.push(NamedLink {
                name: person.name.clone().unwrap_or_default(),
                href: format!("web/item/{}", person.id),
            });
        }
    }
    links
}

/// The details of `item`, with `rows` (from `detail_rows`, or gathered
/// from a series' episodes).
/// The overview's paragraphs, folded away behind "Show description"
/// when they would spoil (ADR 0039).
fn overview_block(paragraphs: Vec<String>, hidden: bool, text: Translations) -> Option<AnyView> {
    if paragraphs.is_empty() {
        return None;
    }
    let overview = view! {
        <div class="overview">
            {paragraphs.into_iter().map(|paragraph| view! { <p>{paragraph}</p> }).collect_view()}
        </div>
    };
    let block = if hidden {
        view! {
            <details class="spoiler">
                <summary>{text.get("FoxdenShowDescription")}</summary>
                {overview}
            </details>
        }
        .into_any()
    } else {
        overview.into_any()
    };
    Some(block)
}

#[component]
pub fn ItemDetails(item: BaseItemDto, rows: Vec<DetailRow>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let tagline = item
        .taglines
        .as_ref()
        .and_then(|taglines| taglines.first())
        .cloned();
    let paragraphs: Vec<String> = item
        .overview
        .as_deref()
        .unwrap_or_default()
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .map(str::to_owned)
        .collect();
    let overview = overview_block(paragraphs, SpoilerProtection::current().hides(&item), text);
    let tags = item.tags.clone().unwrap_or_default();
    let links = external_links(&item);
    let list = (!rows.is_empty()).then(|| {
        view! {
            <dl class="detail-list">
                {rows.into_iter().map(|row| view! {
                    <dt>{text.get(row.label)}</dt>
                    <dd>{comma_separated(row.links)}</dd>
                }).collect_view()}
            </dl>
        }
    });
    view! {
        <section class="details">
            {tagline.map(|tagline| view! { <p class="tagline">{tagline}</p> })}
            {overview}
            {list}
            {(!tags.is_empty()).then(|| view! {
                <div class="pills tags">
                    {tags.into_iter().map(|tag| view! { <span class="pill">{tag}</span> }).collect_view()}
                </div>
            })}
            {(!links.is_empty()).then(|| view! {
                <div class="external-links">
                    {links.into_iter().map(|link| view! {
                        <a class="pill" href=link.href target="_blank" rel="noopener noreferrer">
                            {link.name}
                            <Icon name=IconName::External/>
                        </a>
                    }).collect_view()}
                </div>
            })}
        </section>
    }
}

/// `links` with commas between them.
fn comma_separated(links: Vec<NamedLink>) -> impl IntoView {
    let count = links.len();
    links
        .into_iter()
        .enumerate()
        .map(|(index, link)| {
            let separator = (index + 1 < count).then_some(", ");
            view! { <a href=link.href>{link.name}</a>{separator} }
        })
        .collect_view()
}

/// The providers' pages (`renderLinks`; the DTO has no home page), only
/// with web addresses.
fn external_links(item: &BaseItemDto) -> Vec<NamedLink> {
    let mut links = Vec::new();
    for external in item.external_urls.iter().flatten() {
        if let (Some(name), Some(url)) = (&external.name, &external.url)
            && is_web(url)
        {
            links.push(NamedLink {
                name: name.clone(),
                href: url.clone(),
            });
        }
    }
    links
}

/// Whether `url` is an `http(s)` address (metadata could hold anything).
fn is_web(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

#[cfg(test)]
mod tests {
    use foxden_model::JfGuid;
    use foxden_model::generated::objects::BaseItemPerson;
    use foxden_model::generated::objects::NameGuidPair;

    use super::*;

    fn guid(digit: char) -> JfGuid {
        digit.to_string().repeat(32).parse().expect("a GUID")
    }

    #[test]
    fn rows_follow_jellyfin_web() {
        let item = BaseItemDto {
            r#type: BaseItemKind::Movie,
            genre_items: Some(vec![NameGuidPair {
                id: guid('1'),
                name: Some("Drama".to_owned()),
            }]),
            people: Some(vec![
                BaseItemPerson {
                    id: guid('2'),
                    name: Some("A".to_owned()),
                    r#type: PersonKind::Director,
                    ..BaseItemPerson::default()
                },
                BaseItemPerson {
                    id: guid('3'),
                    name: Some("B".to_owned()),
                    r#type: PersonKind::Director,
                    ..BaseItemPerson::default()
                },
                BaseItemPerson {
                    id: guid('4'),
                    name: Some("C".to_owned()),
                    r#type: PersonKind::Actor,
                    ..BaseItemPerson::default()
                },
            ]),
            ..BaseItemDto::default()
        };
        let rows = detail_rows(&item, None);
        let labels: Vec<&str> = rows.iter().map(|row| row.label).collect();
        assert_eq!(labels, ["Genre", "Directors"], "no writers or studios");
        assert_eq!(rows[1].links[1].href, format!("web/item/{}", guid('3')));
    }

    #[test]
    fn series_without_crew_list_their_episodes() {
        let mut credits = EpisodeCredits::default();
        credits.writers = vec![NamedLink {
            name: "Wes".to_owned(),
            href: "web/item/w".to_owned(),
        }];
        let series = BaseItemDto {
            r#type: BaseItemKind::Series,
            ..BaseItemDto::default()
        };
        let rows = detail_rows(&series, Some(&credits));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(
            (rows[0].label, rows[0].links[0].name.as_str()),
            ("Writer", "Wes")
        );
    }

    #[test]
    fn only_web_addresses_are_linked() {
        assert!(is_web("https://www.themoviedb.org/movie/1"), "https");
        assert!(!is_web("javascript:alert(1)"), "script");
        assert!(!is_web("file:///etc/passwd"), "file");
    }
}
