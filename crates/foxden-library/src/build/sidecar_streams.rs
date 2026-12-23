//! `Sidecars`: a video's external subtitle and audio files, or a track's
//! lyrics files, on a scan (`MediaInfoResolver.GetExternalFiles` over the
//! file's folder and its internal metadata folder) and the streams
//! Jellyfin 10.11 makes of them (`GetExternalStreamsAsync`,
//! `MergeMetadata`): a video's numbered before the file's own streams
//! (`FFProbeVideoInfo.Fetch`), a track's first lyrics file after them
//! (`AudioFileProber.AddExternalLyrics`).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::ordinal_ignore_case;
use foxden_naming::ExternalFile;
use foxden_naming::ExternalKind;
use foxden_naming::external_path_parser;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;

/// A video's or a track's matched sidecar files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sidecars {
    pub subtitles: Vec<ExternalFile>,
    pub audio: Vec<ExternalFile>,
    /// A track's lyrics files.
    pub lyrics: Vec<ExternalFile>,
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
            lyrics: Vec::new(),
        }
    }

    /// The lyrics files of the track at `track_path` among `candidates`.
    #[must_use]
    pub fn find_lyrics(track_path: &str, candidates: &[String]) -> Self {
        Self {
            lyrics: external_path_parser::external_files(
                track_path,
                candidates,
                ExternalKind::Lyric,
            ),
            ..Self::default()
        }
    }

    /// The matched paths, subtitles first (what the item records).
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for file in self.subtitles.iter().chain(&self.audio).chain(&self.lyrics) {
            paths.push(file.path.clone());
        }
        paths
    }

    /// The track's lyrics stream: its first lyrics file, numbered `index`.
    #[must_use]
    pub fn lyric_stream(&self, index: i32) -> Option<MediaStream> {
        let file = self.lyrics.first()?;
        Some(lyric_stream(index, &file.path, file.language.clone()))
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
    let probe = match foxden_probe::probe_sidecar(path) {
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
    let found = foxden_probe::media_info(&probe, &probed).streams;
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

/// A lyrics file's stream (`MediaInfoResolver.GetExternalStreams` for
/// audio: not marked external, as Jellyfin leaves it).
#[must_use]
pub fn lyric_stream(index: i32, path: &str, language: Option<String>) -> MediaStream {
    let mut stream = MediaStream::new(index, MediaStreamType::Lyric);
    stream.path = Some(path.to_owned());
    stream.language = language;
    stream
}

/// The next number after `streams`' (0 for none).
#[must_use]
pub fn next_index(streams: &[MediaStream]) -> i32 {
    streams
        .iter()
        .map(|stream| stream.index + 1)
        .max()
        .unwrap_or(0)
}

/// The source's streams: the external ones as numbered, then the file's
/// own numbered after them.
#[must_use]
pub fn numbered(external: Vec<MediaStream>, own: Vec<MediaStream>) -> Vec<MediaStream> {
    let start = next_index(&external);
    let mut streams = external;
    for (offset, mut stream) in own.into_iter().enumerate() {
        stream.index = start + i32::try_from(offset).unwrap_or(i32::MAX);
        streams.push(stream);
    }
    streams
}

/// The files of each folder, sorted (Jellyfin sorts with the culture's
/// comparer; we sort ignoring case, then ordinally); a missing folder has
/// none. Those in `listed` (the scan's walk saw them) are taken from
/// there, the others read. Blocking.
#[must_use]
pub fn list_folders(
    folders: Vec<PathBuf>,
    mut listed: HashMap<PathBuf, Vec<String>>,
) -> HashMap<PathBuf, Vec<String>> {
    let mut listings = HashMap::new();
    for folder in folders {
        if listings.contains_key(&folder) {
            continue;
        }
        if let Some(mut files) = listed.remove(&folder) {
            files.sort_by_cached_key(|name| (ordinal_ignore_case::fold(name), name.clone()));
            listings.insert(folder, files);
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
        // Folded once per name, not twice per comparison.
        files.sort_by_cached_key(|name| (ordinal_ignore_case::fold(name), name.clone()));
        listings.insert(folder, files);
    }
    listings
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    #[test]
    fn folders_the_walk_listed_are_not_read_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let read = dir.path().join("read");
        std::fs::create_dir(&read).expect("folder");
        std::fs::write(read.join("B.srt"), "").expect("file");
        std::fs::write(read.join("a.srt"), "").expect("file");
        std::fs::create_dir(read.join("c.srt")).expect("a folder named like a file");
        // Not on disk: only the walk's listing can name its files.
        let walked = dir.path().join("walked");
        let walked_files = vec![
            format!("{}/b.ass", walked.display()),
            format!("{}/A.ass", walked.display()),
        ];
        let listed = HashMap::from([(walked.clone(), walked_files)]);
        let folders: Vec<PathBuf> = vec![read.clone(), walked.clone(), dir.path().join("missing")];
        let listings = super::list_folders(folders, listed);
        let names = |folder: &PathBuf| -> Vec<String> {
            listings[folder]
                .iter()
                .map(|path| path.rsplit('/').next().expect("a name").to_owned())
                .collect()
        };
        assert_eq!(
            names(&read),
            ["a.srt", "B.srt"],
            "read, files only, by folded name"
        );
        assert_eq!(
            names(&walked),
            ["A.ass", "b.ass"],
            "taken from the walk, sorted alike"
        );
        assert!(listings[&dir.path().join("missing")].is_empty());
    }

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
        let streams = super::numbered(external, own);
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
