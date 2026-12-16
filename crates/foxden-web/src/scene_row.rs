//! `SceneRow`: a video's chapters with pictures, as jellyfin-web's
//! Scenes row (`renderScenes`: shown only when the first chapter has a
//! picture). Each card plays the video from its chapter: with script
//! the page reloads its player and starts there (`data-autoplay` with
//! the position); without, it opens the item's page.

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::item_image;
use crate::item_row::ItemRow;
use crate::translations::Translations;

const TICKS_PER_SECOND: i64 = 10_000_000;

/// The Scenes row of `item` (nothing without chapter pictures).
#[component]
pub fn SceneRow(item: BaseItemDto) -> impl IntoView {
    let text = expect_context::<Translations>();
    let chapters = item.chapters.clone().unwrap_or_default();
    let pictured = chapters
        .first()
        .is_some_and(|chapter| chapter.image_tag.is_some());
    pictured.then(|| {
        let href = format!("web/item/{}", item.id);
        let cards = chapters
            .iter()
            .enumerate()
            .filter_map(|(index, chapter)| {
                let tag = chapter.image_tag.as_deref()?;
                let image = item_image::chapter(&item, index, tag);
                let placeholder = image.placeholder.clone().unwrap_or_default();
                let start = chapter.start_position_ticks.max(0);
                let seconds = (start / TICKS_PER_SECOND).max(0).to_string();
                let name = chapter.name.clone().unwrap_or_default();
                Some(view! {
                    <a class="card wide scene" href=href.clone() data-autoplay=seconds>
                        <div class="image" style=format!("--aspect:16/9;background-color:{placeholder}")>
                            <CardPicture image=image size=card_picture::WIDE loading=Loading::Lazy/>
                        </div>
                        <span class="name">{name}</span>
                        <span class="year">{running_time(start)}</span>
                    </a>
                })
            })
            .collect_view();
        view! { <ItemRow title=text.get("HeaderScenes").to_owned()>{cards}</ItemRow> }
    })
}

/// A position as jellyfin-web's `getDisplayRunningTime` writes it:
/// `m:ss`, or `h:mm:ss` from an hour.
fn running_time(ticks: i64) -> String {
    let total = ticks / TICKS_PER_SECOND;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foxden_model::generated::objects::ChapterInfo;

    fn chapter(name: &str, seconds: i64, tag: Option<&str>) -> ChapterInfo {
        ChapterInfo {
            name: Some(name.to_owned()),
            start_position_ticks: seconds * TICKS_PER_SECOND,
            image_tag: tag.map(str::to_owned),
            ..ChapterInfo::default()
        }
    }

    fn render(chapters: Vec<ChapterInfo>) -> String {
        let item = BaseItemDto {
            chapters: Some(chapters),
            ..BaseItemDto::default()
        };
        Owner::new().with(|| {
            provide_context(Translations::choose(None, None));
            view! { <SceneRow item/> }.to_html()
        })
    }

    #[test]
    fn scenes_play_from_their_chapter() {
        let html = render(vec![
            chapter("Opening", 0, Some("a1")),
            chapter("Part A", 3725, Some("b2")),
        ]);
        assert!(html.contains(">Scenes</h2>"), "{html}");
        assert!(html.contains(r#"data-autoplay="3725""#), "{html}");
        assert!(html.contains(">1:02:05<"), "{html}");
        assert!(
            html.contains("Images/Chapter/1?quality=90&amp;tag=b2"),
            "{html}"
        );
        assert!(
            !render(vec![chapter("Opening", 0, None)]).contains("Scenes"),
            "no pictures, no row"
        );
        assert_eq!(running_time(65 * TICKS_PER_SECOND), "1:05");
    }
}
