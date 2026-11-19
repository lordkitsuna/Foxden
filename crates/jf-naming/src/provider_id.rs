//! `ProviderId`: an ID tag in a folder or file name (`{tvdb-81189}`,
//! `[imdbid-tt0111161]`), as Sonarr/Radarr can write and Jellyfin reads.

use std::sync::LazyLock;

use regex::Regex;

/// `{provider-id}` or `[providerid-id]`, provider tvdb/tmdb/imdb.
static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\{(?<curly>tvdb|tmdb|imdb)-(?<curly_id>[^}\s]+)\}|\[(?<square>tvdb|tmdb|imdb)id-(?<square_id>[^\]\s]+)\]")
        .expect("built-in pattern compiles")
});

/// A metadata provider named in an ID tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    Tvdb,
    Tmdb,
    Imdb,
}

/// One provider ID from a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderId {
    /// Which provider.
    pub provider: Provider,
    /// The ID as written.
    pub id: String,
}

/// The ID tags in `name`, and `name` with them removed (trimmed).
pub(crate) fn split_provider_ids(name: &str) -> (String, Vec<ProviderId>) {
    let mut ids = Vec::new();
    for captures in TAG.captures_iter(name) {
        let (provider, id) = match (captures.name("curly"), captures.name("square")) {
            (Some(provider), _) => (provider, captures.name("curly_id")),
            (None, Some(provider)) => (provider, captures.name("square_id")),
            (None, None) => continue,
        };
        let provider = match provider.as_str().to_ascii_lowercase().as_str() {
            "tvdb" => Provider::Tvdb,
            "tmdb" => Provider::Tmdb,
            _ => Provider::Imdb,
        };
        if let Some(id) = id {
            ids.push(ProviderId {
                provider,
                id: id.as_str().to_owned(),
            });
        }
    }
    let rest = TAG.replace_all(name, "");
    (rest.trim().to_owned(), ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_tag_styles() {
        let (rest, ids) = split_provider_ids("The Office (2005) {tvdb-73244} [imdbid-tt0386676]");
        assert_eq!(rest, "The Office (2005)");
        assert_eq!(
            ids,
            [
                ProviderId {
                    provider: Provider::Tvdb,
                    id: "73244".to_owned()
                },
                ProviderId {
                    provider: Provider::Imdb,
                    id: "tt0386676".to_owned()
                },
            ]
        );
        assert_eq!(
            split_provider_ids("Plain"),
            ("Plain".to_owned(), Vec::new())
        );
    }
}
