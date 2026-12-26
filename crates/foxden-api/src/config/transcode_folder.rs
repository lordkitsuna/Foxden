//! Where `TranscodingTempPath` may point. The transcode folder is emptied
//! at every start (`DeleteEncodedMediaCache`, every file at any depth) and
//! the process lock makes it writable, so a folder over the media or over
//! the server's own folders would lose them. Jellyfin only checks that the
//! folder exists; Foxden also refuses those, when the setting is saved and
//! again before the folder is emptied at startup (a file edited by hand, a
//! link made since), comparing the paths with links resolved.

use std::path::Component;
use std::path::Path;

use foxden_core::ServerPaths;
use foxden_library::folder_overlap;

/// Why `folder` cannot be the transcode folder (none when it can): it must
/// be absolute and plain, apart from every library folder in `libraries`
/// (ADR 0070: the media belong to the *arr manager), and hold none of the
/// server's own folders (a folder inside the cache, like the default
/// `<cache>/transcodes`, is fine).
#[must_use]
pub fn problems(folder: &Path, libraries: &[&str], paths: &ServerPaths) -> Vec<String> {
    if !folder.is_absolute() {
        return vec!["The folder must be an absolute path.".to_owned()];
    }
    if folder
        .components()
        .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return vec!["The folder must not contain . or .. parts.".to_owned()];
    }
    // Compared as given and with links resolved (`folder_overlap`): a link
    // must not lead the folder into a library, nor hold one.
    let mut problems = Vec::new();
    for location in libraries {
        if folder_overlap::overlaps(folder, Path::new(location)) {
            problems.push(format!(
                "The folder overlaps the library folder {location}: the transcode folder is emptied at every start."
            ));
        }
    }
    let own = [
        paths.data_dir.as_path(),
        paths.config_dir.as_path(),
        paths.cache_dir.as_path(),
        paths.log_dir.as_path(),
        paths.web_dir.as_path(),
        paths.trickplay.root(),
    ];
    for server_folder in own {
        if folder_overlap::is_within(server_folder, folder) {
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
        let media = ["/srv/media/movies"];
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

    #[cfg(unix)]
    #[test]
    fn links_into_the_media_are_refused() {
        let root = tempfile::tempdir().expect("temp dir");
        let media = root.path().join("media");
        std::fs::create_dir_all(media.join("Show")).expect("folders");
        let link = root.path().join("link");
        std::os::unix::fs::symlink(media.join("Show"), &link).expect("a link");
        let server = root.path().join("server");
        let paths = ServerPaths::new(&server, None, None, None, &server.join("web"));
        let location = media.to_string_lossy().into_owned();
        let libraries = [location.as_str()];
        assert!(
            !problems(&link, &libraries, &paths).is_empty(),
            "a link to a folder in a library"
        );
        assert!(
            !problems(&link.join("transcodes"), &libraries, &paths).is_empty(),
            "a folder not made yet below one"
        );
        let to_server = root.path().join("to-server");
        std::fs::create_dir_all(&server).expect("the server's folder");
        std::os::unix::fs::symlink(&server, &to_server).expect("a link");
        assert!(
            !problems(&to_server, &libraries, &paths).is_empty(),
            "a link holding the server's folders"
        );
        assert!(
            problems(&root.path().join("transcodes"), &libraries, &paths).is_empty(),
            "a folder of its own"
        );
    }
}
