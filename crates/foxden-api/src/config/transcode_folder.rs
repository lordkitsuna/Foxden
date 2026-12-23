//! Where `TranscodingTempPath` may point. The transcode folder is emptied
//! at every start (`DeleteEncodedMediaCache`, every file at any depth) and
//! the process lock makes it writable, so a folder over the media or over
//! the server's own folders would lose them. Jellyfin only checks that the
//! folder exists; Foxden also refuses those, when the setting is saved and
//! again before the folder is emptied (a file edited by hand).

use std::path::Component;
use std::path::Path;

use foxden_core::ServerPaths;

/// Why `folder` cannot be the transcode folder (none when it can): it must
/// be absolute and plain, apart from every library folder in `libraries`
/// (ADR 0070: the media belong to the *arr manager), and hold none of the
/// server's own folders (a folder inside the cache, like the default
/// `<cache>/transcodes`, is fine).
#[must_use]
pub fn problems(folder: &Path, libraries: &[String], paths: &ServerPaths) -> Vec<String> {
    if !folder.is_absolute() {
        return vec!["The folder must be an absolute path.".to_owned()];
    }
    if folder
        .components()
        .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return vec!["The folder must not contain . or .. parts.".to_owned()];
    }
    let mut problems = Vec::new();
    for location in libraries {
        let media = Path::new(location);
        if folder.starts_with(media) || media.starts_with(folder) {
            problems.push(format!(
                "The folder overlaps the library folder {location}: the transcode folder is emptied at every start."
            ));
        }
    }
    let own = [
        &paths.data_dir,
        &paths.config_dir,
        &paths.cache_dir,
        &paths.log_dir,
        &paths.web_dir,
    ];
    for server_folder in own
        .into_iter()
        .map(|path| path.as_path())
        .chain([paths.trickplay.root()])
    {
        if server_folder.starts_with(folder) {
            problems.push(format!(
                "The folder holds the server folder {}: the transcode folder is emptied at every start.",
                server_folder.display()
            ));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_apart_from_the_media_and_the_server() {
        let paths = ServerPaths::new(
            Path::new("/var/lib/foxden"),
            None,
            None,
            None,
            Path::new("/usr/share/foxden/web"),
        );
        let media = ["/srv/media/movies".to_owned()];
        let refused = |folder: &str| !problems(Path::new(folder), &media, &paths).is_empty();
        for allowed in [
            "/srv/transcodes",
            "/srv/media/movies-transcodes",
            "/var/lib/foxden/cache/transcodes",
            "/tmp/foxden",
        ] {
            assert!(!refused(allowed), "{allowed} is allowed");
        }
        for folder in [
            "transcodes",
            "/srv/../srv/transcodes",
            "/srv/media/movies",
            "/srv/media/movies/.transcodes",
            "/srv/media",
            "/srv",
            "/",
            "/var/lib/foxden",
            "/var/lib/foxden/cache",
            "/var/lib",
        ] {
            assert!(refused(folder), "{folder} is refused");
        }
    }
}
