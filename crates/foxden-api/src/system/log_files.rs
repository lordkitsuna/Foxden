//! The server's log files as `/System/Logs` lists them: the files in the
//! log folder and the logs in its archive (`LogArchive`).

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

use chrono::DateTime;
use chrono::Utc;
use foxden_model::generated::objects::LogFile;

use crate::system::log_archive::ArchivedLog;
use crate::system::log_archive::LogArchive;

/// Where a log's text is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogSource {
    File(PathBuf),
    Archived {
        archive: LogArchive,
        entry: ArchivedLog,
    },
}

/// `SystemController.GetServerLogs`: the `.txt` and `.log` files directly in
/// the log folder (extension case-sensitive) and the archived logs not also
/// there, newest modification first, then newest creation, then name. An
/// unreadable folder lists nothing.
#[must_use]
pub fn list_log_files(dir: &Path) -> Vec<LogFile> {
    let mut files: Vec<LogFile> = files_in(dir)
        .into_iter()
        .filter(|(name, _)| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension == "txt" || extension == "log")
        })
        .filter_map(|(name, path)| {
            let metadata = fs::metadata(&path).ok()?;
            let modified = metadata.modified().ok()?;
            // .NET on Linux: the birth time when the file system has one.
            let created = metadata.created().unwrap_or(modified);
            Some(LogFile {
                date_created: utc(created).into(),
                date_modified: utc(modified).into(),
                name,
                size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
            })
        })
        .collect();
    for entry in archived(dir) {
        if !files.iter().any(|file| file.name == entry.name) {
            files.push(LogFile {
                date_created: entry.date_created.into(),
                date_modified: entry.date_modified.into(),
                name: entry.name,
                size: i64::try_from(entry.size).unwrap_or(i64::MAX),
            });
        }
    }
    files.sort_by(|left, right| {
        right
            .date_modified
            .cmp(&left.date_modified)
            .then_with(|| right.date_created.cmp(&left.date_created))
            .then_with(|| left.name.cmp(&right.name))
    });
    files
}

/// `GetLogFile`: the file in the log folder whose name equals `name`
/// ignoring case (any extension), else such an archived log.
#[must_use]
pub fn find_log_file(dir: &Path, name: &str) -> Option<LogSource> {
    let file = files_in(dir)
        .into_iter()
        .find(|(file, _)| eq_ignore_case(file, name))
        .map(|(_, path)| LogSource::File(path));
    file.or_else(|| {
        let entry = archived(dir)
            .into_iter()
            .find(|entry| eq_ignore_case(&entry.name, name))?;
        Some(LogSource::Archived {
            archive: LogArchive::in_folder(dir),
            entry,
        })
    })
}

/// The archive's logs; none when it cannot be read.
fn archived(dir: &Path) -> Vec<ArchivedLog> {
    LogArchive::in_folder(dir)
        .entries()
        .unwrap_or_else(|error| {
            tracing::error!(%error, "cannot read the log archive");
            Vec::new()
        })
}

/// The regular files directly in `dir`: (name, path).
fn files_in(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .collect()
}

fn utc(time: SystemTime) -> DateTime<Utc> {
    DateTime::<Utc>::from(time)
}

/// .NET `OrdinalIgnoreCase`: compare per character, upper-cased.
fn eq_ignore_case(left: &str, right: &str) -> bool {
    left.chars()
        .flat_map(char::to_uppercase)
        .eq(right.chars().flat_map(char::to_uppercase))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn lists_logs_newest_first_and_finds_by_name() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("log_20261118.log"), "old").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(dir.path().join("log_20261119.log"), "new!").unwrap();
        fs::write(dir.path().join("notes.txt"), "").unwrap();
        fs::write(dir.path().join("trace.LOG"), "").unwrap();
        fs::create_dir(dir.path().join("sub.log")).unwrap();

        let names: Vec<String> = list_log_files(dir.path())
            .into_iter()
            .map(|file| file.name)
            .collect();
        assert!(
            !names.contains(&"trace.LOG".to_owned()),
            "extensions are case-sensitive"
        );
        assert!(
            !names.contains(&"sub.log".to_owned()),
            "folders are not files"
        );
        let new = names
            .iter()
            .position(|name| name == "log_20261119.log")
            .unwrap();
        let old = names
            .iter()
            .position(|name| name == "log_20261118.log")
            .unwrap();
        assert!(new < old);

        assert!(find_log_file(dir.path(), "LOG_20261119.LOG").is_some());
        assert!(
            find_log_file(dir.path(), "trace.log").is_some(),
            "any extension, any case"
        );
        assert!(find_log_file(dir.path(), "missing.log").is_none());
    }

    #[test]
    fn archived_logs_are_listed_and_found() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("log_20261101.log");
        fs::write(&old, "archived text").unwrap();
        LogArchive::in_folder(dir.path()).add(&old).unwrap();
        fs::write(dir.path().join("log_20261119.log"), "current").unwrap();
        let names: Vec<String> = list_log_files(dir.path())
            .into_iter()
            .map(|file| file.name)
            .collect();
        assert_eq!(
            names,
            ["log_20261119.log", "log_20261101.log"],
            "the archive itself is not listed"
        );
        let Some(LogSource::Archived { archive, entry }) =
            find_log_file(dir.path(), "LOG_20261101.log")
        else {
            panic!("an archived log is found");
        };
        assert_eq!(archive.read(&entry).unwrap(), b"archived text", "its text");
    }
}
