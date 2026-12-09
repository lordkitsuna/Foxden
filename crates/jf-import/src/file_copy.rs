//! `FileCopy`: a file of the source installation that the import puts
//! into this server's folders.

use std::fs;
use std::path::PathBuf;

use crate::import_error::ImportError;

/// One file to copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCopy {
    /// The file in the source installation.
    pub from: PathBuf,
    /// Where it goes here.
    pub to: PathBuf,
}

impl FileCopy {
    /// Hard-links the file when both are on one file system, else copies
    /// it; a file already at `to` is replaced.
    ///
    /// # Errors
    /// The folder cannot be made or the file cannot be read or written.
    pub fn run(&self) -> Result<(), ImportError> {
        if let Some(folder) = self.to.parent() {
            fs::create_dir_all(folder).map_err(|error| ImportError::io(folder, error))?;
        }
        if self.to.exists() {
            fs::remove_file(&self.to).map_err(|error| ImportError::io(&self.to, error))?;
        }
        if fs::hard_link(&self.from, &self.to).is_err() {
            fs::copy(&self.from, &self.to).map_err(|error| ImportError::io(&self.from, error))?;
        }
        Ok(())
    }
}
