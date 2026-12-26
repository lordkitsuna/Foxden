//! `VirtualFolders`: adding, renaming and removing libraries and their
//! media folders, as Jellyfin's `LibraryManager` virtual-folder methods do
//! (stored as rows, ADR 0014). Unlike Jellyfin, a media folder added must
//! be an absolute path apart from the server's own folders
//! ([`VirtualFolders::with_server_folders`]): the server writes to and
//! empties those, and never writes into the media (ADR 0070).

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaPathInfo;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::RenameOutcome;

use crate::LibraryError;
use crate::folder_overlap;

/// The library service.
#[derive(Debug, Clone, Copy)]
pub struct VirtualFolders<'a> {
    database: &'a Database,
    /// Jellyfin's program data path: library ids hash
    /// `<data_dir>/root/default/<Name>` relative to it.
    data_dir: &'a Path,
    path_case: PathCase,
    /// The server's folders besides `data_dir` that no media folder may
    /// overlap (config, cache, log, transcode, trickplay).
    server_folders: &'a [PathBuf],
}

impl<'a> VirtualFolders<'a> {
    /// The service on `database`; ids follow `data_dir` and the server's
    /// `EnableCaseSensitiveItemIds` (`path_case`).
    #[must_use]
    pub const fn new(database: &'a Database, data_dir: &'a Path, path_case: PathCase) -> Self {
        Self {
            database,
            data_dir,
            path_case,
            server_folders: &[],
        }
    }

    /// This service, refusing media folders that overlap `folders` too
    /// (besides the data folder, always refused).
    #[must_use]
    pub const fn with_server_folders(mut self, folders: &'a [PathBuf]) -> Self {
        self.server_folders = folders;
        self
    }

    /// Every shared library (not one a user owns), by name.
    ///
    /// # Errors
    /// The database fails.
    pub async fn list(&self) -> Result<Vec<Library>, LibraryError> {
        Ok(self.database.libraries().shared().await?)
    }

    /// `AddVirtualFolder`: a new library. The name is trimmed and cleaned
    /// of characters a file name cannot hold; a taken name gets a number
    /// (`Movies2`, `Movies3`, ...). Every media folder must exist, be
    /// absolute and lie apart from the server's folders.
    ///
    /// # Errors
    /// The name is blank or a media folder does not exist or is not
    /// allowed (`InvalidArgument`), or the database fails.
    pub async fn add(
        &self,
        name: &str,
        library_type: Option<LibraryType>,
        options: LibraryOptions,
    ) -> Result<Library, LibraryError> {
        if name.trim().is_empty() {
            return Err(LibraryError::InvalidArgument("name".to_owned()));
        }
        for info in &options.path_infos {
            self.check_path(&info.path)?;
            if !is_directory(&info.path).await {
                return Err(LibraryError::InvalidArgument(format!(
                    "The specified path does not exist: {}.",
                    info.path
                )));
            }
        }
        self.insert(name, library_type, options).await
    }

    /// Stores a library without checking its media folders (one the
    /// server keeps as rows, like the Collections library, ADR 0016):
    /// the name made a valid file name, numbered while taken.
    ///
    /// # Errors
    /// The database fails.
    pub async fn insert(
        &self,
        name: &str,
        library_type: Option<LibraryType>,
        options: LibraryOptions,
    ) -> Result<Library, LibraryError> {
        let base = foxden_core::valid_file_name(name.trim());
        let mut library = Library {
            id: self.library_id(&base),
            name: base.clone(),
            library_type,
            options,
        };
        let mut number = 1;
        while !self.database.libraries().insert(&library).await? {
            number += 1;
            library.name = format!("{base}{number}");
            library.id = self.library_id(&library.name);
        }
        Ok(library)
    }

    /// `RemoveVirtualFolder`.
    ///
    /// # Errors
    /// The name is blank, no library has it (`NotFound`), or the database
    /// fails.
    pub async fn remove(&self, name: &str) -> Result<(), LibraryError> {
        let library = self.existing(name).await?;
        self.database.libraries().delete(library.id).await?;
        Ok(())
    }

    /// `RenameVirtualFolder`: the library keeps its id (ADR 0014).
    ///
    /// # Errors
    /// A name is blank (`InvalidArgument`) or the database fails.
    pub async fn rename(&self, name: &str, new_name: &str) -> Result<RenameOutcome, LibraryError> {
        if name.trim().is_empty() {
            return Err(LibraryError::InvalidArgument("name".to_owned()));
        }
        if new_name.trim().is_empty() {
            return Err(LibraryError::InvalidArgument("newName".to_owned()));
        }
        let Some(library) = self.database.libraries().by_name(name).await? else {
            return Ok(RenameOutcome::NotFound);
        };
        Ok(self
            .database
            .libraries()
            .rename(library.id, new_name)
            .await?)
    }

    /// `AddMediaPath`: appends a media folder to the library.
    ///
    /// # Errors
    /// The path is blank or not allowed (`InvalidArgument`), the folder or
    /// the library does not exist (`NotFound`), or the database fails.
    pub async fn add_path(&self, name: &str, info: MediaPathInfo) -> Result<(), LibraryError> {
        if info.path.trim().is_empty() {
            return Err(LibraryError::InvalidArgument("path".to_owned()));
        }
        self.check_path(&info.path)?;
        if !is_directory(&info.path).await {
            return Err(LibraryError::NotFound(
                "The path does not exist.".to_owned(),
            ));
        }
        let mut library = self.existing(name).await?;
        library.options.path_infos.push(info);
        self.save_options(&library).await
    }

    /// `UpdateMediaPath`: Jellyfin re-saves the options without applying
    /// the new path information, so only the library's existence matters.
    ///
    /// # Errors
    /// The name is blank, no library has it (`NotFound`), or the database
    /// fails.
    pub async fn update_path(&self, name: &str) -> Result<(), LibraryError> {
        self.existing(name).await?;
        Ok(())
    }

    /// `RemoveMediaPath`: drops the media folders with exactly this path.
    ///
    /// # Errors
    /// An argument is blank (`InvalidArgument`), no library has the name
    /// (`NotFound`), or the database fails.
    pub async fn remove_path(&self, name: &str, path: &str) -> Result<(), LibraryError> {
        if path.trim().is_empty() {
            return Err(LibraryError::InvalidArgument("path".to_owned()));
        }
        let mut library = self.existing(name).await?;
        library.options.path_infos.retain(|info| info.path != path);
        self.save_options(&library).await
    }

    /// `UpdateLibraryOptions`: replaces the library's options. Media
    /// folders the new options leave out stay (Jellyfin keeps their
    /// shortcuts, so they stay in `Locations` and are still scanned).
    /// Returns whether the library exists (a user's own library, which
    /// their subscriptions fill, does not here). New media folders must be
    /// absolute and apart from the server's folders.
    ///
    /// # Errors
    /// A new media folder is not allowed (`InvalidArgument`), or the
    /// database fails.
    pub async fn update_options(
        &self,
        id: ItemId,
        mut options: LibraryOptions,
    ) -> Result<bool, LibraryError> {
        let Some(library) = self.database.libraries().get_shared(id).await? else {
            return Ok(false);
        };
        for info in &options.path_infos {
            if !library.options.path_infos.contains(info) {
                self.check_path(&info.path)?;
            }
        }
        for info in library.options.path_infos {
            if !options.path_infos.contains(&info) {
                options.path_infos.push(info);
            }
        }
        Ok(self
            .database
            .libraries()
            .update_options(id, &options)
            .await?)
    }

    /// Refuses `path` as a media folder unless it is absolute and neither
    /// holds nor lies in one of the server's folders, compared as given
    /// and with links resolved (`folder_overlap`).
    fn check_path(&self, path: &str) -> Result<(), LibraryError> {
        let folder = Path::new(path);
        if !folder.is_absolute() {
            return Err(LibraryError::InvalidArgument(format!(
                "The path must be absolute: {path}."
            )));
        }
        let mut own = vec![self.data_dir];
        own.extend(self.server_folders.iter().map(PathBuf::as_path));
        for server_folder in own {
            if folder_overlap::overlaps(folder, server_folder) {
                return Err(LibraryError::InvalidArgument(format!(
                    "The path {path} overlaps the server's folder {}.",
                    server_folder.display()
                )));
            }
        }
        Ok(())
    }

    /// The library named `name`.
    async fn existing(&self, name: &str) -> Result<Library, LibraryError> {
        if name.trim().is_empty() {
            return Err(LibraryError::InvalidArgument("name".to_owned()));
        }
        self.database
            .libraries()
            .by_name(name)
            .await?
            .ok_or_else(|| {
                LibraryError::NotFound(format!("The media collection {name} does not exist"))
            })
    }

    async fn save_options(&self, library: &Library) -> Result<(), LibraryError> {
        if self
            .database
            .libraries()
            .update_options(library.id, &library.options)
            .await?
        {
            Ok(())
        } else {
            Err(LibraryError::NotFound(library.name.clone()))
        }
    }

    /// The `CollectionFolder` id of `<data_dir>/root/default/<name>`.
    fn library_id(&self, name: &str) -> ItemId {
        let path = self.data_dir.join("root").join("default").join(name);
        ItemId::from_key(
            ItemKind::CollectionFolder,
            &path.to_string_lossy(),
            &self.data_dir.to_string_lossy(),
            self.path_case,
        )
        .expect("a collection folder has a .NET type and a path")
    }
}

async fn is_directory(path: &str) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_dir())
}
