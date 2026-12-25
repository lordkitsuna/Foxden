//! `VersionChoice`: the versions of a movie or an episode (ADR 0080), as
//! links that reload its page with the one to play, for an item with
//! more than one media source.

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::translations::Translations;

/// The version links of `item`, `chosen` marked as the current one.
#[component]
pub fn VersionChoice(item: BaseItemDto, chosen: String) -> impl IntoView {
    let text = expect_context::<Translations>();
    let sources = item.media_sources.unwrap_or_default();
    (sources.len() > 1).then(|| {
        let id = item.id.to_string();
        let links = sources
            .into_iter()
            .filter_map(|source| {
                let source_id = source.id?;
                let current = source_id.eq_ignore_ascii_case(&chosen).then_some("page");
                let href = format!("web/item/{id}?version={source_id}#player");
                let name = source.name.unwrap_or_else(|| source_id.clone());
                Some(view! { <a class="tab" href=href aria-current=current>{name}</a> })
            })
            .collect_view();
        view! { <nav class="tabs versions" aria-label=text.get("LabelVersion")>{links}</nav> }
    })
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::objects::BaseItemDto;
    use foxden_model::generated::objects::MediaSourceInfo;
    use leptos::prelude::*;

    use super::VersionChoice;
    use crate::translations::Translations;

    fn source(id: &str, name: &str) -> MediaSourceInfo {
        MediaSourceInfo {
            id: Some(id.to_owned()),
            name: Some(name.to_owned()),
            ..MediaSourceInfo::default()
        }
    }

    fn render(item: BaseItemDto, chosen: &str) -> String {
        let chosen = chosen.to_owned();
        Owner::new().with(|| {
            provide_context(Translations::choose(None, None));
            view! { <VersionChoice item chosen/> }.to_html()
        })
    }

    #[test]
    fn each_version_links_to_the_page_playing_it() {
        let item = BaseItemDto {
            media_sources: Some(vec![source("aa", "Heat (1995)"), source("bb", "2160p")]),
            ..BaseItemDto::default()
        };
        let id = item.id.to_string();
        let html = render(item, "BB");
        assert!(html.contains(r#"aria-label="Version""#), "{html}");
        assert!(
            html.contains(&format!(
                r#"href="web/item/{id}?version=aa#player" class="tab">Heat (1995)</a>"#
            )),
            "{html}"
        );
        assert!(
            html.contains(&format!(
                r#"href="web/item/{id}?version=bb#player" aria-current="page" class="tab">2160p</a>"#
            )),
            "the one playing: {html}"
        );
    }

    #[test]
    fn one_source_needs_no_choice() {
        let item = BaseItemDto {
            media_sources: Some(vec![source("aa", "Heat (1995)")]),
            ..BaseItemDto::default()
        };
        assert!(!render(item, "aa").contains("<nav"));
    }
}
