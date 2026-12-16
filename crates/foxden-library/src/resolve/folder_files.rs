//! Lookups in a walked folder shared by the resolvers: extras, sidecar
//! files by exact name, ID tags.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ProviderIds;
use foxden_naming::Provider;
use foxden_naming::TitleYear;
use foxden_naming::extensions;
use foxden_naming::extras;

use crate::resolve::ResolvedExtra;
use crate::walk::FolderTree;

/// The `providers` tags of `names` as provider ids, the first name that
/// has one winning.
pub(crate) fn provider_ids(names: &[&TitleYear], providers: &[Provider]) -> ProviderIds {
    let mut ids = ProviderIds::default();
    for name in names {
        for tag in &name.provider_ids {
            if !providers.contains(&tag.provider) {
                continue;
            }
            let provider = match tag.provider {
                Provider::Tmdb => "Tmdb",
                Provider::Imdb => "Imdb",
                Provider::Tvdb => "Tvdb",
            };
            if ids.get(provider).is_none() {
                ids.set(provider, &tag.id);
            }
        }
    }
    ids
}

/// Extras in an item's own folder: `trailer.`/`sample.<video>` and
/// `theme.<audio>` files not skipped by the ignore patterns, and the media
/// files in its extras folders.
pub(crate) fn folder_extras(tree: &FolderTree, folder: &Path) -> Vec<ResolvedExtra> {
    let mut found = Vec::new();
    for entry in tree.entries(folder) {
        let name = entry.name();
        if entry.is_directory {
            let Some(extra_type) = extras::folder_extra_type(&name) else {
                continue;
            };
            for file in tree.resolvable(&entry.path) {
                let file_name = file.name();
                if !file.is_directory
                    && (extensions::is_video(&file_name) || extensions::is_audio(&file_name))
                {
                    found.push(ResolvedExtra {
                        path: file.path.clone(),
                        extra_type,
                    });
                }
            }
        } else if let Some(extra_type) = extras::file_extra_type(&name)
            && !crate::ignore::is_ignored_path(&entry.path.to_string_lossy())
        {
            found.push(ResolvedExtra {
                path: entry.path.clone(),
                extra_type,
            });
        }
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found
}

/// `path` when the walk saw it as a file in `folder` (exact name, as
/// Jellyfin's `GetFile` on Linux).
pub(crate) fn existing_file(tree: &FolderTree, folder: &Path, path: &Path) -> Option<PathBuf> {
    tree.entries(folder)
        .iter()
        .find(|entry| !entry.is_directory && entry.path == path)
        .map(|entry| entry.path.clone())
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
