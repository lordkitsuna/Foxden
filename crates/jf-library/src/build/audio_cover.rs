//! `AudioCover`: cover art embedded in an audio file, saved to the cache
//! as Jellyfin's `AudioImageProvider` does.
//!
//! The picture comes from the probe (jf-probe copies its bytes, as ffmpeg
//! `-c copy` would). Its file is
//! `<cache>/extracted-audio-images/<first character>/<name>.jpg`, the name
//! being the MD5 of `album-first album artist` for a track with both (one
//! file per album) and the item id otherwise. An existing file is kept, so
//! a changed picture in a file reaches the cache only once that file is
//! deleted (as in Jellyfin).

use std::path::Path;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::SubsecRound;
use chrono::Utc;
use jf_core::ImageSource;
use jf_core::ImageType;
use jf_core::Item;
use jf_core::ItemImage;
use jf_core::ItemKind;
use jf_core::MediaInfo;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_probe::EmbeddedPicture;

/// A picture to save for one item.
#[derive(Debug)]
pub struct AudioCover {
    path: PathBuf,
    data: Vec<u8>,
}

impl AudioCover {
    /// The cover of a probed track or audiobook, if it has one: the
    /// embedded picture whose comment says "front", else "cover", else
    /// the first.
    #[must_use]
    pub fn from_probe(
        item: &Item,
        info: &MediaInfo,
        pictures: Vec<EmbeddedPicture>,
        cache_dir: &Path,
    ) -> Option<Self> {
        if !has_covers(item) {
            return None;
        }
        let streams: Vec<&MediaStream> = info
            .streams
            .iter()
            .filter(|stream| stream.kind == MediaStreamType::EmbeddedImage)
            .collect();
        let chosen = commented(&streams, "front")
            .or_else(|| commented(&streams, "cover"))
            .or_else(|| streams.first().copied())?;
        let index = usize::try_from(chosen.index).ok()?;
        let picture = pictures
            .into_iter()
            .find(|picture| picture.stream_index == index)?;
        if picture.data.is_empty() {
            return None;
        }
        Some(Self {
            path: cover_path(item, cache_dir),
            data: picture.data,
        })
    }

    /// Writes the file unless it exists; the item's primary image, or
    /// `None` (logged) when the file cannot be written or read.
    #[must_use]
    pub fn save(self) -> Option<ItemImage> {
        match write_once(&self.path, &self.data) {
            Ok(modified) => Some(ItemImage {
                source: ImageSource::Embedded,
                ..ItemImage::new(
                    ImageType::Primary,
                    self.path.to_string_lossy().into_owned(),
                    Some(modified),
                )
            }),
            Err(error) => {
                tracing::warn!(file = %self.path.display(), %error, "cannot save embedded cover art");
                None
            }
        }
    }
}

/// Items Jellyfin extracts covers for (`item is Audio`).
const fn has_covers(item: &Item) -> bool {
    matches!(item.kind, ItemKind::Audio | ItemKind::AudioBook)
}

fn commented<'a>(streams: &[&'a MediaStream], word: &str) -> Option<&'a MediaStream> {
    streams.iter().copied().find(|stream| {
        stream
            .comment
            .as_deref()
            .is_some_and(|comment| comment.to_lowercase().contains(word))
    })
}

fn cover_path(item: &Item, cache_dir: &Path) -> PathBuf {
    let album = item
        .audio
        .as_ref()
        .and_then(|audio| audio.album.as_deref())
        .filter(|album| !album.trim().is_empty());
    let artist = item
        .values
        .album_artists
        .first()
        .filter(|artist| !artist.trim().is_empty());
    let id = match (item.kind, album, artist) {
        (ItemKind::Audio, Some(album), Some(artist)) => {
            jf_core::md5_guid(&format!("{album}-{artist}"))
        }
        _ => item.id.as_uuid(),
    };
    let name = format!("{}.jpg", id.simple());
    let prefix = &name[..1];
    cache_dir
        .join("extracted-audio-images")
        .join(prefix)
        .join(&name)
}

/// Writes `data` to `path` unless a file is there (through a temporary
/// file, so a reader never sees half a picture); the file's write time.
fn write_once(path: &Path, data: &[u8]) -> std::io::Result<DateTime<Utc>> {
    if !path.exists() {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, data)?;
        std::fs::rename(&temporary, path)?;
    }
    let modified = std::fs::metadata(path)?.modified()?;
    Ok(DateTime::<Utc>::from(modified).trunc_subsecs(6))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use jf_core::AudioData;
    use jf_core::Item;
    use jf_core::ItemId;
    use jf_core::ItemKind;
    use jf_core::MediaInfo;
    use jf_core::MediaStream;
    use jf_core::MediaStreamType;
    use jf_probe::EmbeddedPicture;

    use super::AudioCover;

    const CACHE: &str = "/cache";

    fn track(kind: ItemKind, album: Option<&str>, artists: &[&str]) -> Item {
        let mut item = Item::new(
            ItemId::from_uuid(uuid::Uuid::from_u128(0xabc)),
            kind,
            "Track",
        );
        item.audio = Some(AudioData {
            album: album.map(str::to_owned),
            ..AudioData::default()
        });
        item.values.album_artists = artists.iter().map(|&artist| artist.to_owned()).collect();
        item
    }

    /// An audio stream, then a picture per comment.
    fn probed(comments: &[Option<&str>]) -> (MediaInfo, Vec<EmbeddedPicture>) {
        let mut info = MediaInfo::default();
        info.streams
            .push(MediaStream::new(0, MediaStreamType::Audio));
        let mut pictures = Vec::new();
        for (offset, comment) in comments.iter().enumerate() {
            let index = offset + 1;
            let mut stream = MediaStream::new(
                i32::try_from(index).expect("small"),
                MediaStreamType::EmbeddedImage,
            );
            stream.comment = comment.map(str::to_owned);
            info.streams.push(stream);
            pictures.push(EmbeddedPicture {
                stream_index: index,
                data: vec![u8::try_from(index).expect("small")],
            });
        }
        (info, pictures)
    }

    fn chosen(comments: &[Option<&str>]) -> Option<u8> {
        let (info, pictures) = probed(comments);
        let item = track(ItemKind::Audio, None, &[]);
        AudioCover::from_probe(&item, &info, pictures, Path::new(CACHE)).map(|cover| cover.data[0])
    }

    #[test]
    fn the_front_cover_wins_then_any_cover_then_the_first() {
        assert_eq!(chosen(&[]), None, "no pictures");
        assert_eq!(chosen(&[Some("Back"), None]), Some(1), "the first");
        assert_eq!(chosen(&[None, Some("Back COVER")]), Some(2), "a cover");
        assert_eq!(
            chosen(&[Some("cover (back)"), Some("Cover (Front)")]),
            Some(2),
            "the front"
        );
        assert_eq!(
            chosen(&[Some("Front"), Some("cover")]),
            Some(1),
            "front before cover"
        );
    }

    #[test]
    fn incomplete_pictures_and_videos_have_no_cover() {
        let (info, mut pictures) = probed(&[None]);
        let mut video = track(ItemKind::Audio, None, &[]);
        video.kind = ItemKind::MusicVideo;
        assert!(
            AudioCover::from_probe(&video, &info, pictures.clone(), Path::new(CACHE)).is_none()
        );
        pictures[0].data.clear();
        let item = track(ItemKind::Audio, None, &[]);
        assert!(AudioCover::from_probe(&item, &info, pictures, Path::new(CACHE)).is_none());
    }

    fn path(item: &Item) -> String {
        super::cover_path(item, Path::new(CACHE))
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn tracks_of_an_album_share_one_file() {
        let album = jf_core::md5_guid("Album-Artist").simple().to_string();
        let expected = format!("/cache/extracted-audio-images/{}/{album}.jpg", &album[..1]);
        assert_eq!(
            path(&track(ItemKind::Audio, Some("Album"), &["Artist", "Other"])),
            expected
        );
        let own = "/cache/extracted-audio-images/0/00000000000000000000000000000abc.jpg";
        for (kind, album, artists) in [
            (ItemKind::Audio, None, &["Artist"][..]),
            (ItemKind::Audio, Some(" "), &["Artist"][..]),
            (ItemKind::Audio, Some("Album"), &[][..]),
            (ItemKind::Audio, Some("Album"), &[" "][..]),
            (ItemKind::AudioBook, Some("Album"), &["Artist"][..]),
        ] {
            assert_eq!(
                path(&track(kind, album, artists)),
                own,
                "{kind:?} {album:?} {artists:?}"
            );
        }
    }

    #[test]
    fn an_existing_file_is_kept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let save = |data: &[u8]| {
            AudioCover {
                path: dir.path().join("a/b.jpg"),
                data: data.to_vec(),
            }
            .save()
            .expect("saved")
        };
        let first = save(b"one");
        let second = save(b"two");
        assert_eq!(first, second, "same file and time");
        assert_eq!(
            std::fs::read(dir.path().join("a/b.jpg")).expect("reads"),
            b"one"
        );
        assert_eq!(
            std::fs::read_dir(dir.path().join("a"))
                .expect("lists")
                .count(),
            1,
            "no temporary left"
        );
    }
}
