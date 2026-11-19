//! The server's log files as `/System/Logs` lists them.

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

use chrono::DateTime;
use chrono::Utc;
use jf_model::generated::objects::LogFile;

/// `SystemController.GetServerLogs`: the `.txt` and `.log` files directly in
/// the log folder (extension case-sensitive), newest modification first,
/// then newest creation, then name. An unreadable folder lists nothing.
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
/// ignoring case (any extension).
#[must_use]
pub fn find_log_file(dir: &Path, name: &str) -> Option<PathBuf> {
    files_in(dir)
        .into_iter()
        .find(|(file, _)| eq_ignore_case(file, name))
        .map(|(_, path)| path)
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
}
