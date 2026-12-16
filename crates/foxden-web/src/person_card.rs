//! `PersonCard`: one person of an item's cast and crew: the photo (or
//! initials), the name, and the role or kind of credit as jellyfin-web's
//! cards word it (`showPersonRoleOrType`).

use foxden_model::generated::enums::PersonKind;
use foxden_model::generated::objects::BaseItemPerson;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::item_image;
use crate::translations::Translations;

/// A card for `person`, linking to their page.
#[component]
pub fn PersonCard(person: BaseItemPerson) -> impl IntoView {
    let text = expect_context::<Translations>();
    let href = format!("web/item/{}", person.id);
    let image = item_image::person(&person);
    let placeholder = image
        .as_ref()
        .and_then(|image| image.placeholder.clone())
        .unwrap_or_default();
    let name = person.name.clone().unwrap_or_default();
    let credit = credit_lines(&person, text);
    let picture = match image {
        Some(image) => {
            view! { <CardPicture image=image size=card_picture::POSTER loading=Loading::Lazy/> }
                .into_any()
        }
        None => {
            view! { <span class="initials" aria-hidden="true">{initials(&name)}</span> }.into_any()
        }
    };
    view! {
        <a class="card person" href=href>
            <div class="image" style=format!("--aspect:2/3;background-color:{placeholder}")>{picture}</div>
            <span class="name">{name}</span>
            {credit.into_iter().map(|line| view! { <span class="year">{line}</span> }).collect_view()}
        </a>
    }
}

/// "as Role" for actors and guest stars, else the kind of credit and the
/// role where it adds something (cardBuilder's rules).
fn credit_lines(person: &BaseItemPerson, text: Translations) -> Vec<String> {
    let kind = text.get(person.r#type.as_str()).to_owned();
    let Some(role) = person.role.as_deref().filter(|role| !role.is_empty()) else {
        return vec![kind];
    };
    if matches!(person.r#type, PersonKind::Actor | PersonKind::GuestStar) {
        return vec![text.format("PersonRole", role)];
    }
    let role_lower = role.to_lowercase();
    let kind_lower = person.r#type.as_str().to_lowercase();
    if role_lower == kind_lower {
        vec![kind]
    } else if role_lower.contains(&kind_lower) {
        vec![role.to_owned()]
    } else {
        vec![kind, role.to_owned()]
    }
}

/// Up to two initials of `name`.
fn initials(name: &str) -> String {
    let mut letters = String::new();
    for word in name.split_whitespace().take(2) {
        letters.extend(word.chars().next());
    }
    letters.to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_take_the_first_two_words() {
        assert_eq!(initials("al pacino"), "AP");
        assert_eq!(initials("Cher"), "C");
        assert_eq!(initials("Denis Villeneuve Jr."), "DV");
    }
}
