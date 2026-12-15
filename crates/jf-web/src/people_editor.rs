//! The metadata editor's people (P23.5a2): a row per credit (name,
//! kind, role and a box removing it) and an empty row adding one, as
//! jellyfin-web's `personEditor` edits them one by one. jellyfin-web
//! offers no reordering, so neither does this; it shows the role for
//! actors and guest stars only, this one for every credit (writers and
//! producers carry roles too).

use leptos::prelude::*;
use serde_json::Map;
use serde_json::Value;

use crate::posted_form::PostedForm;
use crate::translations::Translations;

/// The kinds a credit may have, in jellyfin-web's order (`PersonKind`
/// without `Unknown`); each is also its label's key.
const KINDS: [&str; 24] = [
    "Actor",
    "Director",
    "Composer",
    "Writer",
    "GuestStar",
    "Producer",
    "Conductor",
    "Lyricist",
    "Arranger",
    "Engineer",
    "Mixer",
    "Remixer",
    "Creator",
    "Artist",
    "AlbumArtist",
    "Author",
    "Illustrator",
    "Penciller",
    "Inker",
    "Colorist",
    "Letterer",
    "CoverArtist",
    "Editor",
    "Translator",
];

/// Whether items of `kind` have people to edit (not people, genres,
/// studios and channels).
pub fn is_shown(kind: &str) -> bool {
    !matches!(
        kind,
        "Person" | "Genre" | "Studio" | "MusicGenre" | "TvChannel"
    )
}

/// The form field of row `index`'s `part`.
fn field_name(index: usize, part: &str) -> String {
    format!("People.{index}.{part}")
}

/// The item's credits (`People`).
fn people(item: &Value) -> &[Value] {
    item.get("People")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// The rows of `item`'s credits, then an empty one.
pub fn rows(item: &Value, text: Translations) -> AnyView {
    let credits = people(item);
    let mut rows: Vec<AnyView> = Vec::with_capacity(credits.len() + 1);
    for (index, person) in credits.iter().enumerate() {
        rows.push(row(index, Some(person), text));
    }
    rows.push(row(credits.len(), None, text));
    view! {
        <h2>{text.get("People")}</h2>
        {rows}
    }
    .into_any()
}

/// One credit's row, or the empty row adding one.
fn row(index: usize, person: Option<&Value>, text: Translations) -> AnyView {
    let part = |key: &str| {
        person
            .and_then(|person| person.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let name = part("Name");
    let role = part("Role");
    let kind = person.map_or_else(|| "Actor".to_owned(), |_| part("Type"));
    let mut options: Vec<AnyView> = Vec::with_capacity(KINDS.len() + 1);
    if !KINDS.contains(&kind.as_str()) {
        options.push(
            view! { <option value=kind.clone() selected=true>{kind.clone()}</option> }.into_any(),
        );
    }
    for known in KINDS {
        options.push(
            view! { <option value=known selected=known == kind>{text.get(known)}</option> }
                .into_any(),
        );
    }
    let remove = person.map(|_| {
        view! {
            <label class="settings-toggle">
                <input type="checkbox" name=field_name(index, "Remove") value="true"/>
                {text.get("Delete")}
            </label>
        }
    });
    let name_label = if person.is_some() {
        text.get("LabelName")
    } else {
        text.get("Add")
    };
    view! {
        <div class="person-row">
            <label class="settings-field">
                {name_label}
                <input class="text-field" type="text" name=field_name(index, "Name") value=name autocomplete="off"/>
            </label>
            <label class="settings-field">
                {text.get("LabelType")}
                <select name=field_name(index, "Type")>{options}</select>
            </label>
            <label class="settings-field">
                {text.get("LabelPersonRole")}
                <input class="text-field" type="text" name=field_name(index, "Role") value=role autocomplete="off"/>
            </label>
            {remove}
        </div>
    }
    .into_any()
}

/// Writes the posted rows into `item`'s `People`: credits keep their
/// order, removed ones and rows without a name are left out, and the
/// empty row's credit goes last. Without rows in the form, the people
/// stay as they are.
pub fn apply(item: &mut Map<String, Value>, form: &PostedForm) {
    if !form.has(&field_name(0, "Name")) {
        return;
    }
    let mut stored = match item.remove("People") {
        Some(Value::Array(people)) => people.into_iter(),
        _ => Vec::new().into_iter(),
    };
    let mut edited = Vec::new();
    let mut index = 0;
    while let Some(name) = form.value(&field_name(index, "Name")) {
        let known = stored.next();
        let name = name.trim();
        if !name.is_empty() && !form.has(&field_name(index, "Remove")) {
            let mut person = match known {
                Some(Value::Object(person)) => person,
                _ => Map::new(),
            };
            person.insert("Name".to_owned(), Value::from(name));
            if let Some(kind) = form.value(&field_name(index, "Type")) {
                person.insert("Type".to_owned(), Value::from(kind));
            }
            let role = form
                .value(&field_name(index, "Role"))
                .map(str::trim)
                .filter(|role| !role.is_empty());
            person.insert("Role".to_owned(), role.map_or(Value::Null, Value::from));
            edited.push(Value::Object(person));
        }
        index += 1;
    }
    item.insert("People".to_owned(), Value::Array(edited));
}
