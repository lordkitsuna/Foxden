//! `Sidecars`: a video's external subtitle and audio files on a scan
//! (`MediaInfoResolver.GetExternalFiles` over the video's folder and its
//! internal metadata folder) and the streams Jellyfin 10.11 makes of them
//! (`GetExternalStreamsAsync`, `MergeMetadata`), numbered before the
//! file's own streams (`FFProbeVideoInfo.Fetch`).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use jf_core::ItemId;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_core::ordinal_ignore_case;
use jf_naming::ExternalFile;
use jf_naming::ExternalKind;
use jf_naming::external_path_parser;
use jf_probe::ProbedFile;
use jf_probe::ProbedItem;

/// A video's matched sidecar files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sidecars {
    pub subtitles: Vec<ExternalFile>,
    pub audio: Vec<ExternalFile>,
}

impl Sidecars {
    /// The sidecars of the video at `video_path` among `candidates` (its
    /// folder's files, then its metadata folder's, each sorted).
    #[must_use]
    pub fn find(video_path: &str, candidates: &[String]) -> Self {
        Self {
            subtitles: external_path_parser::external_files(
                video_path,
                candidates,
                ExternalKind::Subtitle,
            ),
            audio: external_path_parser::external_files(
                video_path,
                candidates,
                ExternalKind::Audio,
            ),
        }
    }

    /// The matched paths, subtitles first (what the item records).
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        let mut paths = Vec::with_capacity(self.subtitles.len() + self.audio.len());
        for file in self.subtitles.iter().chain(&self.audio) {
            paths.push(file.path.clone());
        }
        paths
    }

    /// The external streams, numbered from 0 (subtitles, then audio);
    /// files that do not probe are left out, as Jellyfin logs and skips
    /// them. Blocking.
    #[must_use]
    pub fn streams(&self) -> Vec<MediaStream> {
        let mut streams = Vec::new();
        for (files, kind) in [
            (&self.subtitles, MediaStreamType::Subtitle),
            (&self.audio, MediaStreamType::Audio),
        ] {
            for file in files {
                add_streams(&mut streams, file, kind);
            }
        }
        streams
    }
}

/// The streams of `kind` in the sidecar `file`, merged with what its name
/// says, appended to `streams` with the next numbers.
fn add_streams(streams: &mut Vec<MediaStream>, file: &ExternalFile, kind: MediaStreamType) {
    let path = Path::new(&file.path);
    let probe = match jf_probe::probe_sidecar(path) {
        Ok(probe) => probe,
        Err(error) => {
            tracing::warn!(file = %file.path, %error, "cannot probe external file");
            return;
        }
    };
    let probed = ProbedFile {
        item: if kind == MediaStreamType::Audio {
            ProbedItem::Audio
        } else {
            ProbedItem::Video
        },
        video_type: None,
        path,
    };
    let found = jf_probe::media_info(&probe, &probed).streams;
    let single = found.len() == 1;
    for mut stream in found.into_iter().filter(|stream| stream.kind == kind) {
        stream.index = i32::try_from(streams.len()).unwrap_or(i32::MAX);
        if single {
            stream.flags.is_default = file.flags.is_default;
            stream.flags.is_forced |= file.flags.is_forced;
            stream.flags.is_hearing_impaired |= file.flags.is_hearing_impaired;
        }
        merge_metadata(&mut stream, file);
        streams.push(stream);
    }
}

/// `MergeMetadata`: the file's path, and the name's title and language
/// where the probe found none.
fn merge_metadata(stream: &mut MediaStream, file: &ExternalFile) {
    stream.path = Some(file.path.clone());
    stream.is_external = true;
    if stream.title.as_deref().is_none_or(str::is_empty) {
        stream.title = file.title.clone().filter(|title| !title.is_empty());
    }
    if stream.language.as_deref().is_none_or(str::is_empty) {
        stream.language = file
            .language
            .clone()
            .filter(|language| !language.is_empty());
    }
}

/// The source's streams: the external ones as numbered, then the file's
/// own numbered after them.
#[must_use]
pub fn numbered(external: Vec<MediaStream>, own: Vec<MediaStream>) -> Vec<MediaStream> {
    let start = external
        .iter()
        .map(|stream| stream.index + 1)
        .max()
        .unwrap_or(0);
    let mut streams = external;
    for (offset, mut stream) in own.into_iter().enumerate() {
        stream.index = start + i32::try_from(offset).unwrap_or(i32::MAX);
        streams.push(stream);
    }
    streams
}

/// `<metadata>/library/<id[..2]>/<id>` (`BaseItem.GetInternalMetadataPath`),
/// where downloaded and uploaded subtitles go.
#[must_use]
pub fn internal_metadata_folder(metadata_dir: &Path, id: ItemId) -> PathBuf {
    let hex = id.as_uuid().simple().to_string();
    metadata_dir.join("library").join(&hex[..2]).join(hex)
}

/// The files of each folder, sorted (Jellyfin sorts with the culture's
/// comparer; we sort ignoring case, then ordinally); a missing folder has
/// none. Blocking.
#[must_use]
pub fn list_folders(folders: Vec<PathBuf>) -> HashMap<PathBuf, Vec<String>> {
    let mut listings = HashMap::new();
    for folder in folders {
        if listings.contains_key(&folder) {
            continue;
        }
        let mut files = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&folder) {
            for entry in entries.flatten() {
                if entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_file() || kind.is_symlink() && entry.path().is_file())
                {
                    files.push(entry.path().to_string_lossy().into_owned());
                }
            }
        }
        files.sort_by(|left, right| {
            ordinal_ignore_case::fold(left)
                .cmp(&ordinal_ignore_case::fold(right))
                .then_with(|| left.cmp(right))
        });
        listings.insert(folder, files);
    }
    listings
}

#[cfg(test)]
mod tests {
    use jf_core::MediaStream;
    use jf_core::MediaStreamType;

    use super::numbered;

    #[test]
    fn external_streams_come_first() {
        let external = vec![
            MediaStream::new(0, MediaStreamType::Subtitle),
            MediaStream::new(1, MediaStreamType::Audio),
        ];
        let own = vec![
            MediaStream::new(0, MediaStreamType::Video),
            MediaStream::new(1, MediaStreamType::Audio),
        ];
        let streams = numbered(external, own);
        let numbers: Vec<(i32, MediaStreamType)> = streams
            .iter()
            .map(|stream| (stream.index, stream.kind))
            .collect();
        assert_eq!(
            numbers,
            [
                (0, MediaStreamType::Subtitle),
                (1, MediaStreamType::Audio),
                (2, MediaStreamType::Video),
                (3, MediaStreamType::Audio)
            ]
        );
    }
}
