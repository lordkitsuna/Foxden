//! `add_person`: Jellyfin's `PeopleHelper.AddPerson`, which merges
//! duplicate credits.

use foxden_core::PersonKind;
use foxden_core::ordinal_ignore_case;

use crate::metadata::nfo_data::NfoPerson;

/// Roles that are really a kind of credit.
const ROLE_KINDS: [(&str, PersonKind); 4] = [
    ("GuestStar", PersonKind::GuestStar),
    ("Director", PersonKind::Director),
    ("Producer", PersonKind::Producer),
    ("Writer", PersonKind::Writer),
];

/// Adds `person` to `people`: a role naming a credit kind becomes that
/// kind; a guest star upgrades an actor of the same name; an actor merges
/// with an actor or guest star of the same name (filling in a missing
/// role); anyone else merges with the same name and kind.
pub fn add_person(people: &mut Vec<NfoPerson>, mut person: NfoPerson) {
    person.person.name = person.person.name.trim().to_owned();
    if let Some(role) = person.person.role.as_deref() {
        for (name, kind) in ROLE_KINDS {
            if ordinal_ignore_case::eq(role, name) {
                person.person.kind = kind;
            }
        }
    }
    let same_name =
        |existing: &NfoPerson| ordinal_ignore_case::eq(&existing.person.name, &person.person.name);
    match person.person.kind {
        PersonKind::GuestStar => {
            if let Some(existing) = people
                .iter_mut()
                .find(|existing| same_name(existing) && existing.person.kind == PersonKind::Actor)
            {
                existing.person.kind = PersonKind::GuestStar;
                merge(existing, &person);
                return;
            }
            push_or_merge(people, person);
        }
        PersonKind::Actor => {
            let found = people.iter_mut().find(|existing| {
                same_name(existing)
                    && matches!(
                        existing.person.kind,
                        PersonKind::Actor | PersonKind::GuestStar
                    )
            });
            match found {
                Some(existing) => {
                    let missing = existing.person.role.as_deref().is_none_or(str::is_empty);
                    if missing
                        && person
                            .person
                            .role
                            .as_deref()
                            .is_some_and(|role| !role.is_empty())
                    {
                        existing.person.role.clone_from(&person.person.role);
                    }
                    merge(existing, &person);
                }
                None => people.push(person),
            }
        }
        _ => push_or_merge(people, person),
    }
}

/// The same name and kind merges; anything else is added.
fn push_or_merge(people: &mut Vec<NfoPerson>, person: NfoPerson) {
    let found = people.iter_mut().find(|existing| {
        ordinal_ignore_case::eq(&existing.person.name, &person.person.name)
            && existing.person.kind == person.person.kind
    });
    match found {
        Some(existing) => merge(existing, &person),
        None => people.push(person),
    }
}

/// `MergeExisting`: later order and picture win when present.
fn merge(existing: &mut NfoPerson, person: &NfoPerson) {
    if person.sort_order.is_some() {
        existing.sort_order = person.sort_order;
    }
    if person.image_url.is_some() {
        existing.image_url.clone_from(&person.image_url);
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::Person;

    use super::*;

    fn credit(name: &str, kind: PersonKind, role: Option<&str>, order: Option<i32>) -> NfoPerson {
        NfoPerson {
            person: Person {
                name: name.to_owned(),
                kind,
                role: role.map(str::to_owned),
            },
            sort_order: order,
            image_url: None,
        }
    }

    #[test]
    fn merges_like_jellyfin() {
        let mut people = Vec::new();
        add_person(
            &mut people,
            credit(" Ann ", PersonKind::Actor, Some(""), None),
        );
        add_person(
            &mut people,
            credit("ann", PersonKind::Actor, Some("Holo"), Some(2)),
        );
        add_person(
            &mut people,
            credit("Ann", PersonKind::GuestStar, None, None),
        );
        add_person(
            &mut people,
            credit("Bob", PersonKind::Actor, Some("director"), None),
        );
        add_person(
            &mut people,
            credit("Bob", PersonKind::Director, None, Some(1)),
        );
        let summary: Vec<(&str, PersonKind, Option<&str>, Option<i32>)> = people
            .iter()
            .map(|entry| {
                (
                    entry.person.name.as_str(),
                    entry.person.kind,
                    entry.person.role.as_deref(),
                    entry.sort_order,
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("Ann", PersonKind::GuestStar, Some("Holo"), Some(2)),
                ("Bob", PersonKind::Director, Some("director"), Some(1)),
            ]
        );
    }
}
