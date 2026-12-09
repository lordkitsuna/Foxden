//! `JellyfinLibraries`: the libraries of a Jellyfin installation
//! (`root/default/<Name>/`: `options.xml`, `<name>.mblink` files with the
//! media folders, an empty `<type>.collection` file), imported as rows
//! (ADR 0014) with Jellyfin's ids.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use jf_core::ItemId;
use jf_core::Library;
use jf_core::LibraryOptions;
use jf_core::LibraryType;
use jf_core::MediaPathInfo;
use jf_db::Database;
use uuid::Uuid;

use crate::import_error::ImportError;
use crate::jellyfin_source::JellyfinSource;

/// The `Type` of a library's folder item.
const LIBRARY_FOLDER_TYPE: &str = "MediaBrowser.Controller.Entities.CollectionFolder";

/// A Jellyfin installation's libraries, ready to store.
#[derive(Debug, Clone, PartialEq)]
pub struct JellyfinLibraries {
    /// The libraries, sorted by folder name, with Jellyfin's ids.
    pub libraries: Vec<Library>,
}

impl JellyfinLibraries {
    /// Reads the libraries in `source`'s `root/default`, their media
    /// folders mapped to this host; the Collections library's folder
    /// becomes ours (`data_dir` is this server's program data folder).
    ///
    /// # Errors
    /// A library folder or its options cannot be read, or the database
    /// has no folder item for it.
    pub fn read(source: &JellyfinSource, data_dir: &Path) -> Result<Self, ImportError> {
        let folder = source.folders().program_data.join("root").join("default");
        let mut names = Vec::new();
        for entry in fs::read_dir(&folder).map_err(|error| ImportError::io(&folder, error))? {
            let entry = entry.map_err(|error| ImportError::io(&folder, error))?;
            if entry.path().is_dir() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        names.sort();
        let ours = jf_library::collections_path(data_dir)
            .to_string_lossy()
            .into_owned();
        let mut libraries = Vec::new();
        for name in names {
            libraries.push(read_library(source, &folder.join(&name), &name, &ours)?);
        }
        Ok(Self { libraries })
    }

    /// Stores the libraries in an empty library table.
    ///
    /// # Errors
    /// The server has libraries already, or the database fails.
    pub async fn import(&self, database: &Database) -> Result<(), ImportError> {
        let libraries = database.libraries();
        let existing = libraries.all().await.map_err(ImportError::target)?;
        if !existing.is_empty() {
            return Err(ImportError::Unsupported(
                "this server has libraries already; import into a new database".to_owned(),
            ));
        }
        for library in &self.libraries {
            let inserted = libraries
                .insert(library)
                .await
                .map_err(ImportError::target)?;
            if !inserted {
                return Err(ImportError::Unsupported(format!(
                    "two libraries are named {:?}",
                    library.name
                )));
            }
        }
        Ok(())
    }
}

/// One library folder `root/default/<name>`.
fn read_library(
    source: &JellyfinSource,
    folder: &Path,
    name: &str,
    our_collections: &str,
) -> Result<Library, ImportError> {
    let options_path = folder.join("options.xml");
    let mut options: LibraryOptions = if options_path.is_file() {
        let text = fs::read_to_string(&options_path)
            .map_err(|error| ImportError::io(&options_path, error))?;
        jf_library::metadata::from_xml(&text).map_err(|error| {
            ImportError::Unsupported(format!("{}: {error}", options_path.display()))
        })?
    } else {
        LibraryOptions::default()
    };
    let mut library_type = None;
    let mut links = Vec::new();
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(folder).map_err(|error| ImportError::io(folder, error))? {
        entries.push(
            entry
                .map_err(|error| ImportError::io(folder, error))?
                .path(),
        );
    }
    entries.sort();
    for path in entries {
        let extension = path.extension().and_then(|extension| extension.to_str());
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        match extension {
            Some(extension) if extension.eq_ignore_ascii_case("collection") => {
                library_type = collection_type(stem);
            }
            Some(extension) if extension.eq_ignore_ascii_case("mblink") => {
                let text =
                    fs::read_to_string(&path).map_err(|error| ImportError::io(&path, error))?;
                links.push(text.trim().trim_end_matches(['/', '\\']).to_owned());
            }
            _ => {}
        }
    }
    // `options.xml` is the record; `.mblink` files fill in when it lists
    // no folders (older installations).
    if options.path_infos.is_empty() {
        options.path_infos = links
            .into_iter()
            .map(|path| MediaPathInfo { path })
            .collect();
    }
    for info in &mut options.path_infos {
        info.path = media_folder(source, &info.path, our_collections);
    }
    Ok(Library {
        id: library_id(source, name)?,
        name: name.to_owned(),
        library_type,
        options,
    })
}

/// A stored media folder on this host: Jellyfin's collections folder is
/// ours, the rest go through the source's path map.
fn media_folder(source: &JellyfinSource, stored: &str, our_collections: &str) -> String {
    let mapped = source.paths().map(stored);
    let theirs = source.folders().data.join("collections");
    if mapped == theirs {
        our_collections.to_owned()
    } else {
        mapped.to_string_lossy().into_owned()
    }
}

/// `CollectionTypeOptions` from the `<type>.collection` file name
/// (ignoring case, as Jellyfin does).
fn collection_type(stem: &str) -> Option<LibraryType> {
    let lower = stem.to_ascii_lowercase();
    lower.parse::<LibraryType>().ok()
}

/// The library's folder item id in Jellyfin's database (its path is
/// `<program data>/root/default/<name>` as Jellyfin saw it).
fn library_id(source: &JellyfinSource, name: &str) -> Result<ItemId, ImportError> {
    let context = "finding a library's folder item";
    let mut statement = source
        .connection()
        .prepare("SELECT Id, Path FROM BaseItems WHERE Type = ?1")
        .map_err(|error| ImportError::database(context, error))?;
    let rows = statement
        .query_map([LIBRARY_FOLDER_TYPE], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(|error| ImportError::database(context, error))?;
    for row in rows {
        let (id, path) = row.map_err(|error| ImportError::database(context, error))?;
        let Some(path) = path else {
            continue;
        };
        let last = path.rsplit(['/', '\\']).next().unwrap_or_default();
        if last == name {
            let id = Uuid::parse_str(&id).map_err(|error| {
                ImportError::Unsupported(format!("the library id {id:?} is not a GUID: {error}"))
            })?;
            return Ok(ItemId::from_uuid(id));
        }
    }
    Err(ImportError::Unsupported(format!(
        "the database has no folder item for the library {name:?}"
    )))
}
