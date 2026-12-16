//! `LogArchive`: old log files kept compressed in one zstd file in the log
//! folder, `archive.log.zst`, instead of being deleted (an extension).
//!
//! Each log is one entry: a zstd skippable frame holding a small JSON
//! header (name, dates, sizes), then the log as one zstd frame. The file
//! is an ordinary zstd stream (`zstdcat` prints every log in order and
//! skips the headers), an entry is appended without touching the others,
//! and one log reads back without decompressing the rest.

use std::fs;
use std::fs::File;
use std::io;
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;
use serde::Serialize;

/// The archive's file name in the log folder.
pub const ARCHIVE_NAME: &str = "archive.log.zst";

/// zstd level for archived logs: slow to write, small, as fast to read
/// as any level.
const LEVEL: i32 = 19;
/// The skippable frame magic used for entry headers (0x184D2A50 to
/// 0x184D2A5F are skippable; the last nibble is ours to choose).
const HEADER_MAGIC: u32 = 0x184D_2A5A;
/// Headers are a few hundred bytes; anything larger is not ours.
const MAX_HEADER: u32 = 64 * 1024;

/// One archived log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ArchivedLog {
    pub name: String,
    pub date_created: DateTime<Utc>,
    pub date_modified: DateTime<Utc>,
    /// The log's size before compression.
    pub size: u64,
    /// The compressed frame's length.
    pub compressed_size: u64,
    /// Where the entry (its header) starts in the archive (found on
    /// reading, not stored).
    #[serde(skip)]
    pub start: u64,
    /// Where the compressed frame starts (found on reading).
    #[serde(skip)]
    pub offset: u64,
}

/// The archive file in a log folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogArchive {
    path: PathBuf,
}

/// The archive's entries and where the last whole one ends.
struct Index {
    entries: Vec<ArchivedLog>,
    end: u64,
}

impl LogArchive {
    #[must_use]
    pub fn in_folder(log_dir: &Path) -> Self {
        Self {
            path: log_dir.join(ARCHIVE_NAME),
        }
    }

    /// The archived logs, oldest first; none when there is no archive.
    ///
    /// # Errors
    /// The archive cannot be read.
    pub fn entries(&self) -> io::Result<Vec<ArchivedLog>> {
        Ok(self.index()?.entries)
    }

    /// The log `entry` names, decompressed.
    ///
    /// # Errors
    /// The archive cannot be read or the frame is damaged.
    pub fn read(&self, entry: &ArchivedLog) -> io::Result<Vec<u8>> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(entry.offset))?;
        zstd::decode_all(file.take(entry.compressed_size))
    }

    /// Compresses the log at `path` into the archive, then deletes it. A
    /// log archived already (a run stopped between the two) is only
    /// deleted; a damaged end left by a stopped write is cut off first.
    ///
    /// # Errors
    /// The log or the archive cannot be read or written; the log stays.
    pub fn add(&self, path: &Path) -> io::Result<()> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "log name"))?
            .to_owned();
        let index = self.index()?;
        if !index.entries.iter().any(|entry| entry.name == name) {
            let metadata = fs::metadata(path)?;
            let modified = metadata.modified()?;
            let frame = zstd::compress_file(path, LEVEL)?;
            let entry = ArchivedLog {
                name,
                date_created: utc(metadata.created().unwrap_or(modified)),
                date_modified: utc(modified),
                size: metadata.len(),
                compressed_size: u64::try_from(frame.len()).unwrap_or(u64::MAX),
                start: 0,
                offset: 0,
            };
            let header = serde_json::to_vec(&entry).map_err(io::Error::other)?;
            let mut archive = File::options()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&self.path)?;
            archive.set_len(index.end)?;
            archive.seek(SeekFrom::Start(index.end))?;
            let mut bytes = Vec::with_capacity(8 + header.len() + frame.len());
            bytes.extend_from_slice(&HEADER_MAGIC.to_le_bytes());
            let header_length = u32::try_from(header.len()).map_err(io::Error::other)?;
            bytes.extend_from_slice(&header_length.to_le_bytes());
            bytes.extend_from_slice(&header);
            bytes.extend_from_slice(&frame);
            archive.write_all(&bytes)?;
            archive.sync_data()?;
        }
        fs::remove_file(path)
    }

    /// Drops the oldest logs until the archive is at most `max_bytes`,
    /// rewriting it beside itself and renaming; returns how many went.
    ///
    /// # Errors
    /// The archive cannot be read or written.
    pub fn trim(&self, max_bytes: u64) -> io::Result<usize> {
        let index = self.index()?;
        if index.end <= max_bytes {
            return Ok(0);
        }
        let mut dropped = 0;
        let mut keep_from = index.end;
        for entry in &index.entries {
            if index.end - entry.start <= max_bytes {
                keep_from = entry.start;
                break;
            }
            dropped += 1;
        }
        let partial = self.path.with_extension("zst.partial");
        let mut source = File::open(&self.path)?;
        source.seek(SeekFrom::Start(keep_from))?;
        let mut target = File::create(&partial)?;
        io::copy(&mut source.take(index.end - keep_from), &mut target)?;
        target.sync_data()?;
        fs::rename(&partial, &self.path)?;
        Ok(dropped)
    }

    /// Reads the entry headers, stopping at the first that is not whole.
    fn index(&self) -> io::Result<Index> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Index {
                    entries: Vec::new(),
                    end: 0,
                });
            }
            Err(error) => return Err(error),
        };
        let length = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let mut entries = Vec::new();
        let mut end = 0;
        while let Some(entry) = next_entry(&mut reader, end, length)? {
            end = entry.offset + entry.compressed_size;
            entries.push(entry);
        }
        if end < length {
            tracing::warn!(
                archive = ARCHIVE_NAME,
                end,
                length,
                "the log archive has a damaged end"
            );
        }
        Ok(Index { entries, end })
    }
}

/// The entry at `start`, or `None` at the end or at a damaged entry.
fn next_entry(
    reader: &mut BufReader<File>,
    start: u64,
    length: u64,
) -> io::Result<Option<ArchivedLog>> {
    if length.saturating_sub(start) < 8 {
        return Ok(None);
    }
    reader.seek(SeekFrom::Start(start))?;
    let mut prefix = [0_u8; 8];
    reader.read_exact(&mut prefix)?;
    let [m0, m1, m2, m3, l0, l1, l2, l3] = prefix;
    let magic = u32::from_le_bytes([m0, m1, m2, m3]);
    let header_length = u32::from_le_bytes([l0, l1, l2, l3]);
    if magic != HEADER_MAGIC || header_length > MAX_HEADER {
        return Ok(None);
    }
    let offset = start + 8 + u64::from(header_length);
    if offset > length {
        return Ok(None);
    }
    let mut header = vec![0_u8; usize::try_from(header_length).map_err(io::Error::other)?];
    reader.read_exact(&mut header)?;
    let Ok(mut entry) = serde_json::from_slice::<ArchivedLog>(&header) else {
        return Ok(None);
    };
    if offset + entry.compressed_size > length {
        return Ok(None);
    }
    entry.start = start;
    entry.offset = offset;
    Ok(Some(entry))
}

fn utc(time: SystemTime) -> DateTime<Utc> {
    DateTime::<Utc>::from(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_log(folder: &Path, name: &str, lines: usize) -> PathBuf {
        let path = folder.join(name);
        let text: String = (0..lines)
            .map(|line| {
                format!(
                    "2026-12-07T10:00:{:02}Z INFO foxden_api: request {line} served in 3 ms\n",
                    line % 60
                )
            })
            .collect();
        fs::write(&path, text).expect("writes the log");
        path
    }

    #[test]
    fn logs_go_in_small_and_come_back_whole() {
        let folder = tempfile::tempdir().expect("a folder");
        let first = write_log(folder.path(), "log.2026-12-01.log", 5000);
        let original = fs::read(&first).expect("reads");
        let second = write_log(folder.path(), "log.2026-12-02.log", 10);
        let archive = LogArchive::in_folder(folder.path());
        archive.add(&first).expect("archives");
        archive.add(&second).expect("archives");
        assert!(!first.exists() && !second.exists(), "the logs are gone");
        let entries = archive.entries().expect("lists");
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(
            names,
            ["log.2026-12-01.log", "log.2026-12-02.log"],
            "oldest first"
        );
        assert_eq!(entries[0].size, original.len() as u64, "the original size");
        let archived = fs::metadata(folder.path().join(ARCHIVE_NAME))
            .expect("exists")
            .len();
        assert!(
            archived * 20 < original.len() as u64,
            "compressed: {archived} of {}",
            original.len()
        );
        assert_eq!(
            archive.read(&entries[0]).expect("reads back"),
            original,
            "the same bytes"
        );
        // A plain zstd reader skips the headers and prints both logs.
        let all = zstd::decode_all(File::open(folder.path().join(ARCHIVE_NAME)).expect("opens"))
            .expect("plain zstd");
        assert_eq!(
            all.len(),
            original.len() + entries[1].size as usize,
            "every log, in order"
        );
    }

    #[test]
    fn a_damaged_end_is_cut_and_a_repeat_only_deletes() {
        let folder = tempfile::tempdir().expect("a folder");
        let archive = LogArchive::in_folder(folder.path());
        let first = write_log(folder.path(), "one.log", 100);
        archive.add(&first).expect("archives");
        let whole = fs::metadata(folder.path().join(ARCHIVE_NAME))
            .expect("exists")
            .len();
        let mut file = File::options()
            .append(true)
            .open(folder.path().join(ARCHIVE_NAME))
            .expect("opens");
        file.write_all(&[HEADER_MAGIC.to_le_bytes().as_slice(), &[7; 4096]].concat())
            .expect("writes half a header and garbage");
        drop(file);
        assert_eq!(
            archive.entries().expect("lists").len(),
            1,
            "the damaged end is not an entry"
        );
        let again = write_log(folder.path(), "one.log", 100);
        archive.add(&again).expect("deletes");
        assert!(!again.exists(), "deleted");
        assert_eq!(
            archive.entries().expect("lists").len(),
            1,
            "not archived twice"
        );
        let second = write_log(folder.path(), "two.log", 100);
        archive.add(&second).expect("archives");
        let entries = archive.entries().expect("lists");
        assert_eq!(entries.len(), 2, "appended after the cut");
        let length = fs::metadata(folder.path().join(ARCHIVE_NAME))
            .expect("exists")
            .len();
        assert_eq!(
            length,
            entries[1].offset + entries[1].compressed_size,
            "nothing left after the last entry"
        );
        assert_eq!(
            entries[1].start, whole,
            "written where the whole part ended"
        );
    }

    #[test]
    fn trimming_drops_the_oldest() {
        let folder = tempfile::tempdir().expect("a folder");
        let archive = LogArchive::in_folder(folder.path());
        for day in 1..=3 {
            let log = write_log(folder.path(), &format!("log.2026-12-0{day}.log"), 200 * day);
            archive.add(&log).expect("archives");
        }
        let entries = archive.entries().expect("lists");
        let last_two = entries[2].offset + entries[2].compressed_size - entries[1].start;
        assert_eq!(archive.trim(last_two).expect("trims"), 1, "one dropped");
        let names: Vec<String> = archive
            .entries()
            .expect("lists")
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(
            names,
            ["log.2026-12-02.log", "log.2026-12-03.log"],
            "the newest kept"
        );
        let kept = archive.entries().expect("lists");
        assert!(
            archive
                .read(&kept[0])
                .is_ok_and(|bytes| bytes.len() as u64 == kept[0].size),
            "still readable"
        );
        assert_eq!(
            archive.trim(u64::MAX).expect("trims"),
            0,
            "nothing over the cap"
        );
    }
}
