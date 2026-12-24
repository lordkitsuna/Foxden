//! User names as Jellyfin checks and compares them (`UserManager`).

use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use uuid::Uuid;

/// The longest user name a sign-in accepts, in UTF-8 bytes; a longer one
/// is a wrong name (audit, 2026-12-23). Jellyfin's column allows 255 UTF-16
/// units, at most 765 bytes, so no Jellyfin user name is longer.
pub const MAX_USERNAME_BYTES: usize = 1024;

/// .NET `string.ToUpperInvariant`: each character upper-cased on its own; a
/// character whose upper case is several characters (e.g. `ß`) stays as is.
#[must_use]
pub fn normalize_username(name: &str) -> String {
    name.chars()
        .map(|character| {
            let mut upper = character.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => character,
            }
        })
        .collect()
}

/// `ValidUsernameRegex` (`^(?!\s)[\w\ \-'._@+]+(?<!\s)$`), with .NET's `\w` =
/// `[\p{L}\p{Mn}\p{Nd}\p{Pc}]`; the only white space allowed is an inner
/// space.
#[must_use]
pub fn is_valid_username(name: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[\p{L}\p{Mn}\p{Nd}\p{Pc} \-'._@+]+$").expect("the pattern is valid")
    });
    PATTERN.is_match(name) && !name.starts_with(' ') && !name.ends_with(' ')
}

/// The folder below `users` (`<config>/users`) holding the files of the
/// user `username` (Jellyfin's layout): their name, except for `.` and
/// `..`, which are valid user names but would name `users` itself or the
/// folder above it; those take their `id` instead.
#[must_use]
pub fn user_folder(users: &Path, username: &str, id: Uuid) -> PathBuf {
    match username {
        "." | ".." => users.join(id.simple().to_string()),
        name => users.join(name),
    }
}

/// `InitializeAsync`'s first user name: the account the server runs as
/// (.NET `Environment.UserName`), or `MyJellyfinUser` when it is blank or
/// not a valid user name.
#[must_use]
pub fn default_username(account: Option<&str>) -> String {
    match account {
        Some(name) if !name.trim().is_empty() && is_valid_username(name) => name.to_owned(),
        _ => "MyJellyfinUser".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_like_to_upper_invariant() {
        assert_eq!(normalize_username("Erin"), "ERIN");
        assert_eq!(normalize_username("äsa"), "ÄSA");
        assert_eq!(normalize_username("straße"), "STRAßE");
    }

    #[test]
    fn validates_like_jellyfin() {
        for name in ["erin", "Erin O'Neil", "a.b-c_d@e+f", "Zoë", "名前", "user1"] {
            assert!(is_valid_username(name), "{name}");
        }
        for name in ["", " erin", "erin ", "erin!", "a/b", "tab\tname", "emoji😀"] {
            assert!(!is_valid_username(name), "{name}");
        }
    }

    #[test]
    fn default_name() {
        assert_eq!(default_username(Some("jellyfin")), "jellyfin");
        assert_eq!(default_username(Some("bad name!")), "MyJellyfinUser");
        assert_eq!(default_username(None), "MyJellyfinUser");
    }

    #[test]
    fn user_folders_stay_below_users() {
        let users = Path::new("/config/users");
        let id = Uuid::nil();
        assert_eq!(super::user_folder(users, "erin", id), users.join("erin"));
        assert_eq!(super::user_folder(users, "...", id), users.join("..."));
        for name in [".", ".."] {
            let folder = super::user_folder(users, name, id);
            assert_eq!(folder.parent(), Some(users), "{name}");
            assert_eq!(folder, users.join(id.simple().to_string()));
        }
    }
}
