//! `ANV_DEBUG`: the variable Mesa's Intel driver (ANV, Mesa 26.3) keeps
//! Vulkan Video behind (docs/pitfalls.md). Mesa reads it once, when the
//! process creates its first Vulkan instance.

/// The variable's name.
pub const VARIABLE: &str = "ANV_DEBUG";

/// The words that turn on ANV's video decoding and encoding.
pub const VIDEO_WORDS: [&str; 2] = ["video-decode", "video-encode"];

/// `current`, the variable's value if it is set, with the video words
/// added where it lacks them.
#[must_use]
pub fn with_video(current: Option<&str>) -> String {
    let mut words: Vec<&str> = current
        .unwrap_or_default()
        .split([',', ' ', '\n'])
        .filter(|word| !word.is_empty())
        .collect();
    for video in VIDEO_WORDS {
        if !names(&words.join(","), video) {
            words.push(video);
        }
    }
    words.join(",")
}

/// Whether this process's `ANV_DEBUG` turns on `word`.
#[cfg(feature = "vulkan")]
pub(crate) fn switched_on(word: &str) -> bool {
    std::env::var(VARIABLE).is_ok_and(|value| names(&value, word))
}

/// Whether the value `value` names `word`, as Mesa reads it
/// (`parse_debug_string`: words split at commas, spaces and new lines;
/// `all` names every word).
fn names(value: &str, word: &str) -> bool {
    value
        .split([',', ' ', '\n'])
        .any(|named| named == word || named == "all")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_as_mesa_reads_them() {
        assert!(names("video-decode,video-encode", "video-encode"));
        assert!(names("video-decode, video-encode", "video-decode"));
        assert!(names("all", "video-decode"));
        assert!(!names("video-decode", "video-encode"));
        assert!(!names("video", "video-decode"));
        assert!(!names("", "video-decode"));
    }

    #[test]
    fn video_words_are_added_to_what_is_set() {
        assert_eq!(with_video(None), "video-decode,video-encode");
        assert_eq!(with_video(Some("")), "video-decode,video-encode");
        assert_eq!(
            with_video(Some("bindless video-decode")),
            "bindless,video-decode,video-encode"
        );
        assert_eq!(with_video(Some("all")), "all");
    }
}
