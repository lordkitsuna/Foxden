//! `FilterPanel`: jellyfin-web's filter dialog as a disclosure under a
//! library page's toolbar: a GET form of check boxes (the fixed choices
//! the tab offers, then the genres, parental ratings, tags and years
//! `/Items/Filters` lists, with any chosen value it no longer lists),
//! applied with OK and cleared with Reset. The library page leaves the
//! listed values out (`/Items/Filters` reads the whole library):
//! `navigation.js` fetches them (`FilterValues`, from the address in
//! `data-filter-values`) when the dialog opens.

use foxden_model::generated::objects::QueryFiltersLegacy;
use leptos::prelude::*;

use crate::library_filters;
use crate::library_filters::CHOICES;
use crate::library_filters::ChoiceLabel;
use crate::library_filters::FilterSection;
use crate::library_filters::LibraryFilters;
use crate::library_query::LibraryQuery;
use crate::translations::Translations;

/// The sections of fixed choices, in the dialog's order.
const SECTIONS: [FilterSection; 4] = [
    FilterSection::Status,
    FilterSection::SeriesStatus,
    FilterSection::Features,
    FilterSection::VideoTypes,
];

/// The element holding the listed values, which `navigation.js` swaps.
const VALUES_CLASS: &str = "filter-values";

/// The filter disclosure of `query`'s tab (nothing for a tab without
/// filters); `options` are the values `/Items/Filters` found, or none
/// yet when `values_href` names where they are (`FilterValues`).
#[component]
pub fn FilterPanel(
    query: LibraryQuery,
    options: QueryFiltersLegacy,
    #[prop(optional)] values_href: Option<String>,
) -> impl IntoView {
    let text = expect_context::<Translations>();
    library_filters::has_dialog(&query.tab).then(|| {
        let filters = &query.filters;
        let count = filters.count();
        let mut fixed = Vec::new();
        for section in SECTIONS {
            let boxes: Vec<_> = CHOICES
                .iter()
                .filter(|choice| {
                    choice.section == section && library_filters::offers(&query.tab, choice)
                })
                .map(|choice| {
                    let label = match choice.label {
                        ChoiceLabel::Key(key) => text.get(key).to_owned(),
                        ChoiceLabel::Text(label) => label.to_owned(),
                    };
                    check_box("f", choice.id.to_owned(), label, filters.is_chosen(choice))
                })
                .collect();
            if !boxes.is_empty() {
                fixed.push(group(text.get(section.label_key()), boxes));
            }
        }
        let values = values_view(&query, options, text);
        let summary = if count == 0 {
            text.get("Filters").to_owned()
        } else {
            format!("{} ({count})", text.get("Filters"))
        };
        let cleared = LibraryQuery {
            filters: LibraryFilters::default(),
            ..query.clone()
        }
        .with_start(0);
        let narrowing = query
            .narrowing_fields()
            .into_iter()
            .map(|(name, value)| view! { <input type="hidden" name=name value=value/> })
            .collect_view();
        view! {
            <details class="filter-panel" data-filter-values=values_href>
                <summary class="button secondary">{summary}</summary>
                <form method="get" action=query.page.clone()>
                    <input type="hidden" name="tab" value=query.tab.id/>
                    <input type="hidden" name="sort" value=query.sort.value/>
                    <input type="hidden" name="order" value=query.order.api()/>
                    {narrowing}
                    <div class="filter-groups">{fixed}{values}</div>
                    <div class="actions">
                        <button class="button" type="submit">{text.get("ButtonOk")}</button>
                        <a class="button secondary" href=cleared>{text.get("Reset")}</a>
                    </div>
                </form>
            </details>
        }
    })
}

/// The values of `query`'s tab that `options` (`/Items/Filters`) list,
/// alone: what `navigation.js` puts into an open filter dialog.
#[component]
pub fn FilterValues(query: LibraryQuery, options: QueryFiltersLegacy) -> impl IntoView {
    let text = expect_context::<Translations>();
    library_filters::has_dialog(&query.tab).then(|| values_view(&query, options, text))
}

/// The genres, ratings, tags and years `options` list, and those
/// `query` chose.
fn values_view(
    query: &LibraryQuery,
    options: QueryFiltersLegacy,
    text: Translations,
) -> impl IntoView + use<> {
    let filters = &query.filters;
    let years: Vec<String> = filters.years.iter().map(i32::to_string).collect();
    let listed_years: Vec<String> = options
        .years
        .unwrap_or_default()
        .iter()
        .map(i32::to_string)
        .collect();
    let named = [
        FilterGroup {
            heading: "Genres",
            name: "genres",
            listed: options.genres.unwrap_or_default(),
            chosen: filters.genres.clone(),
        },
        FilterGroup {
            heading: "HeaderParentalRatings",
            name: "ratings",
            listed: options.official_ratings.unwrap_or_default(),
            chosen: filters.ratings.clone(),
        },
        FilterGroup {
            heading: "Tags",
            name: "tags",
            listed: options.tags.unwrap_or_default(),
            chosen: filters.tags.clone(),
        },
        FilterGroup {
            heading: "HeaderYears",
            name: "years",
            listed: listed_years,
            chosen: years,
        },
    ];
    let mut values = Vec::new();
    for FilterGroup {
        heading,
        name,
        listed,
        chosen,
    } in named
    {
        let boxes: Vec<_> = merged(listed, &chosen)
            .into_iter()
            .map(|value| {
                let checked = chosen.contains(&value);
                check_box(name, value.clone(), value, checked)
            })
            .collect();
        if !boxes.is_empty() {
            values.push(group(text.get(heading), boxes));
        }
    }
    view! { <div class=VALUES_CLASS>{values}</div> }
}

/// One group of check boxes in the filter dialog.
struct FilterGroup {
    /// The translation key of its heading.
    heading: &'static str,
    /// The form field's name.
    name: &'static str,
    /// The values the library has.
    listed: Vec<String>,
    /// The values the query chose.
    chosen: Vec<String>,
}

/// `listed` with the chosen values it lacks after it (jellyfin-web's
/// `merge`), so a choice can still be cleared.
fn merged(mut listed: Vec<String>, chosen: &[String]) -> Vec<String> {
    for value in chosen {
        if !listed.contains(value) {
            listed.push(value.clone());
        }
    }
    listed
}

fn group(heading: &str, boxes: Vec<AnyView>) -> AnyView {
    let heading = heading.to_owned();
    view! {
        <fieldset class="filter-group">
            <legend>{heading}</legend>
            {boxes}
        </fieldset>
    }
    .into_any()
}

fn check_box(name: &'static str, value: String, label: String, checked: bool) -> AnyView {
    view! {
        <label class="check">
            <input type="checkbox" name=name value=value checked=checked/>
            <span>{label}</span>
        </label>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_query::LibraryParams;
    use crate::library_view;
    use foxden_model::generated::enums::CollectionType;

    fn render(raw: &str, tab: &str, options: QueryFiltersLegacy) -> String {
        let tabs = library_view::tabs(Some(CollectionType::Movies));
        let params = LibraryParams {
            tab: Some(tab.to_owned()),
            ..LibraryParams::default()
        };
        let query = LibraryQuery::from_params("abc", &params, raw, tabs);
        Owner::new().with(|| {
            provide_context(Translations::choose(None, None));
            view! { <FilterPanel query options/> }.to_html()
        })
    }

    #[test]
    fn the_panel_checks_what_the_address_chose() {
        let options = QueryFiltersLegacy {
            genres: Some(vec!["Drama".to_owned(), "Action".to_owned()]),
            years: Some(vec![1995]),
            ..QueryFiltersLegacy::default()
        };
        let html = render("f=unplayed&genres=Western", "movies", options);
        assert!(html.contains("Filters (2)"), "{html}");
        assert!(html.contains(r#"value="unplayed" checked"#), "{html}");
        assert!(
            html.contains(r#"value="hd""#),
            "movies have video types: {html}"
        );
        assert!(
            !html.contains(r#"value="continuing""#),
            "no series status: {html}"
        );
        let drama = html.find(r#"value="Drama""#).expect("listed");
        let western = html.find(r#"value="Western" checked"#).expect("kept");
        assert!(
            drama < western,
            "a chosen value no longer listed comes last"
        );
        assert!(html.contains(r#"name="years" value="1995""#), "{html}");
        assert!(
            html.contains(r#"href="web/library/abc?tab=movies&amp;sort=SortName"#),
            "reset: {html}"
        );
        assert!(
            !render("", "genres", QueryFiltersLegacy::default()).contains("filter-panel"),
            "genre tiles have no panel"
        );
    }

    #[test]
    fn the_values_come_when_the_dialog_opens() {
        let tabs = library_view::tabs(Some(CollectionType::Movies));
        let params = LibraryParams {
            tab: Some("movies".to_owned()),
            ..LibraryParams::default()
        };
        let query = LibraryQuery::from_params("abc", &params, "genres=Western", tabs);
        let (panel, values) = Owner::new().with(|| {
            provide_context(Translations::choose(None, None));
            let href = "web/library/abc/filters?genres=Western".to_owned();
            let options = QueryFiltersLegacy::default();
            let panel =
                view! { <FilterPanel query=query.clone() options values_href=href/> }.to_html();
            let options = QueryFiltersLegacy {
                genres: Some(vec!["Drama".to_owned()]),
                ..QueryFiltersLegacy::default()
            };
            (panel, view! { <FilterValues query options/> }.to_html())
        });
        assert!(
            panel.contains(r#"data-filter-values="web/library/abc/filters?genres=Western""#),
            "where the values are: {panel}"
        );
        assert!(!panel.contains("Drama"), "not listed yet: {panel}");
        assert!(
            panel.contains(r#"value="Western" checked"#),
            "a chosen value shows meanwhile: {panel}"
        );
        assert!(
            values.contains(r#"<div class="filter-values">"#)
                && values.contains(r#"value="Drama""#),
            "the values alone: {values}"
        );
    }
}
