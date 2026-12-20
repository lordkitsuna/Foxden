//! Jellyfin's `EncodingHelper.ContainerValidationRegex`
//! (`^[a-zA-Z0-9\-\._,|]{0,40}$`): the container and codec names a client
//! may hand to ffmpeg's command line.

/// Whether `name` matches `ContainerValidationRegex`.
#[must_use]
pub fn is_valid(name: &str) -> bool {
    // Every allowed character is one byte, so bytes count characters.
    name.len() <= 40
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._,|".contains(&byte))
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_match_the_pattern() {
        assert!(super::is_valid("h264,hevc"));
        assert!(super::is_valid("mp4|m4v-x.y_z"));
        assert!(super::is_valid(""));
        assert!(super::is_valid(&"a".repeat(40)));
        assert!(!super::is_valid(&"a".repeat(41)));
        assert!(!super::is_valid("aac;rm"));
        assert!(!super::is_valid("aac "));
        assert!(!super::is_valid("é"));
    }
}
