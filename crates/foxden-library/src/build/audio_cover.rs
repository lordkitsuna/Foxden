//! `audio_cover`: the cover art embedded in a track, as Jellyfin's
//! `AudioImageProvider` picks and names it.
//!
//! Its file is
//! `<cache>/extracted-audio-images/<first character>/<name>.jpg`, the name
//! being the MD5 of `album-first album artist` for a track with both (one
//! file per album) and the item id otherwise. An existing file is kept, so
//! a changed picture in a file reaches the cache only once that file is
//! deleted (as in Jellyfin).

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::MediaInfo;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_probe::EmbeddedPicture;

use crate::build::extracted_image::Existing;
use crate::build::extracted_image::ExtractedImage;

/// The cover of a probed track or audiobook, if it has one: the
/// embedded picture whose comment says "front", else "cover", else the
/// first.
#[must_use]
pub fn audio_cover(
    item: &Item,
    info: &MediaInfo,
    pictures: &[EmbeddedPicture],
    cache_dir: &Path,
) -> Option<ExtractedImage> {
    if !has_covers(item) {
        return None;
    }
    let index = chosen_stream(info)?;
    let picture = pictures
        .iter()
        .find(|picture| picture.stream_index == index)?;
    if picture.data.is_empty() {
        return None;
    }
    Some(ExtractedImage {
        kind: ImageType::Primary,
        path: cover_path(item, cache_dir),
        data: picture.data.clone(),
        existing: Existing::Keep,
    })
}

/// The stream of the embedded picture a track's cover is taken from:
/// the one whose comment says "front", else "cover", else the first.
#[must_use]
pub fn chosen_stream(info: &MediaInfo) -> Option<usize> {
    let streams: Vec<&MediaStream> = info
        .streams
        .iter()
        .filter(|stream| stream.kind == MediaStreamType::EmbeddedImage)
        .collect();
    let chosen = commented(&streams, "front")
        .or_else(|| commented(&streams, "cover"))
        .or_else(|| streams.first().copied())?;
    usize::try_from(chosen.index).ok()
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
            foxden_core::md5_guid(&format!("{album}-{artist}"))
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use foxden_core::AudioData;
    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;
    use foxden_core::MediaInfo;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;
    use foxden_probe::EmbeddedPicture;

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
        super::audio_cover(&item, &info, &pictures, Path::new(CACHE)).map(|cover| cover.data[0])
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
        assert!(super::audio_cover(&video, &info, &pictures, Path::new(CACHE)).is_none());
        pictures[0].data.clear();
        let item = track(ItemKind::Audio, None, &[]);
        assert!(super::audio_cover(&item, &info, &pictures, Path::new(CACHE)).is_none());
    }

    fn path(item: &Item) -> String {
        super::cover_path(item, Path::new(CACHE))
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn tracks_of_an_album_share_one_file() {
        let album = foxden_core::md5_guid("Album-Artist").simple().to_string();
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
}
