//! `ContainerHelper`: comma-separated container and codec lists in device
//! profiles (`mp4,m4v`; a leading `-` makes a list of exclusions).
//!
//! Jellyfin has two overloads that differ on empty values, and profiles
//! use both, so both are kept:
//! [`contains_container`] (the `string` one: an empty input matches only an
//! exclusion list, even when the profile list is empty) and
//! [`contains_container_or_empty`] (the span one: an empty profile list
//! matches everything, the input included when empty).

/// `ContainsContainer(string? profileContainers, string? inputContainer)`.
#[must_use]
pub fn contains_container(profile: Option<&str>, input: Option<&str>) -> bool {
    let (list, negative) = split_negative(profile);
    match input.filter(|input| !input.is_empty()) {
        None => negative,
        Some(input) => matches(list, negative, input),
    }
}

/// `ContainsContainer(string? profileContainers, ReadOnlySpan<char>
/// inputContainer)`.
#[must_use]
pub fn contains_container_or_empty(profile: Option<&str>, input: &str) -> bool {
    let (list, negative) = split_negative(profile);
    matches(list, negative, input)
}

/// `ContainsContainer(profile, isNegativeList: false, input)` with the
/// span overload: `-` is not read as an exclusion.
#[must_use]
pub fn contains_listed(profile: Option<&str>, input: &str) -> bool {
    matches(profile, false, input)
}

/// `Split`: the list's entries, empty ones dropped.
#[must_use]
pub fn split(list: Option<&str>) -> Vec<&str> {
    list.map_or_else(Vec::new, |list| {
        list.split(',').filter(|entry| !entry.is_empty()).collect()
    })
}

/// A leading `-` marks an exclusion list.
fn split_negative(profile: Option<&str>) -> (Option<&str>, bool) {
    match profile.and_then(|list| list.strip_prefix('-')) {
        Some(rest) => (Some(rest), true),
        None => (profile, false),
    }
}

/// The span overload's body: an empty profile list allows all; otherwise
/// whether any non-empty input entry equals (ignoring ASCII case) any
/// non-empty profile entry, inverted for exclusion lists.
fn matches(profile: Option<&str>, negative: bool, input: &str) -> bool {
    let Some(profile) = profile.filter(|profile| !profile.is_empty()) else {
        return true;
    };
    for wanted in input.split(',').filter(|entry| !entry.is_empty()) {
        let listed = profile
            .split(',')
            .any(|entry| !entry.is_empty() && entry.eq_ignore_ascii_case(wanted));
        if listed {
            return !negative;
        }
    }
    negative
}

#[cfg(test)]
mod tests {
    use super::contains_container;
    use super::contains_container_or_empty;
    use super::contains_listed;
    use super::split;

    #[test]
    fn splits() {
        assert_eq!(split(Some("mp4,,m4v,")), ["mp4", "m4v"]);
        assert!(split(None).is_empty());
    }

    /// Jellyfin's `ContainerHelperTests`.
    #[test]
    fn jellyfins_cases() {
        for (profile, input) in [
            ("mp3,mpeg", "mp3"),
            ("mp3,mpeg,avi", "mp3,avi"),
            ("-mp3,mpeg", "avi"),
            ("-mp3,mpeg,avi", "mp4,jpg"),
        ] {
            assert!(
                contains_container(Some(profile), Some(input)),
                "{profile} {input}"
            );
            assert!(
                contains_container_or_empty(Some(profile), input),
                "{profile} {input}"
            );
        }
        for (profile, input) in [
            ("mp3,mpeg", Some("avi")),
            ("mp3,mpeg,avi", Some("mp4,jpg")),
            ("mp3,mpeg", None),
            ("mp3,mpeg", Some("")),
            ("-mp3,mpeg", Some("mp3")),
            ("-mp3,mpeg,avi", Some("mpeg,avi")),
            (",mp3,", Some(",avi,")),
            ("-,mp3,", Some(",mp3,")),
        ] {
            assert!(
                !contains_container(Some(profile), input),
                "{profile} {input:?}"
            );
            if let Some(input) = input {
                assert!(
                    !contains_container_or_empty(Some(profile), input),
                    "{profile} {input}"
                );
            }
        }
    }

    #[test]
    fn empty_values_differ_between_the_overloads() {
        for profile in [None, Some("")] {
            assert!(
                contains_container_or_empty(profile, ""),
                "an empty profile allows all"
            );
            assert!(contains_container_or_empty(profile, "mp4"));
            assert!(
                !contains_container(profile, None),
                "an empty input matches nothing"
            );
            assert!(contains_container(profile, Some("MP4")));
        }
        assert!(
            contains_container(Some("-mp4"), None),
            "an exclusion list matches nothing given"
        );
        assert!(
            contains_container(Some("MKV,webm"), Some("mkv")),
            "case is ignored"
        );
    }

    #[test]
    fn listed_entries_never_exclude() {
        assert!(
            contains_listed(Some("-h264"), "-h264"),
            "`-` is part of the name"
        );
        assert!(!contains_listed(Some("-h264"), "hevc"));
        assert!(contains_listed(None, "hevc"));
    }
}
