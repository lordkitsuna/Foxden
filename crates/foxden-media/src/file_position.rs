//! `EncodingHelper.FindIndex`: a stream's position in its own file. Jellyfin
//! 10.11 numbers a source's external streams (sidecar subtitles, then
//! external audio) before the file's own, so `MediaStream::index` is a file
//! position only without sidecars; this is the position among the
//! streams with the same `path` (the file's own have none).

use foxden_core::MediaStream;

/// The position of the stream numbered `index` among `streams` of the same
/// file; `None` when no stream has that index.
#[must_use]
pub fn file_position(streams: &[MediaStream], index: i32) -> Option<usize> {
    let wanted = streams.iter().find(|stream| stream.index == index)?;
    let mut position = 0;
    for stream in streams {
        if stream.index == index {
            return Some(position);
        }
        if stream.path == wanted.path {
            position += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    fn stream(index: i32, path: Option<&str>) -> MediaStream {
        let mut stream = MediaStream::new(index, MediaStreamType::Subtitle);
        stream.path = path.map(str::to_owned);
        stream.is_external = path.is_some();
        stream
    }

    #[test]
    fn positions_within_each_file() {
        let streams = [
            stream(0, Some("/m/a.en.srt")),
            stream(1, Some("/m/a.mks")),
            stream(2, Some("/m/a.mks")),
            stream(3, None),
            stream(4, None),
            stream(5, None),
        ];
        assert_eq!(super::file_position(&streams, 0), Some(0));
        assert_eq!(
            super::file_position(&streams, 2),
            Some(1),
            "second track of the .mks"
        );
        assert_eq!(
            super::file_position(&streams, 3),
            Some(0),
            "the video's first stream"
        );
        assert_eq!(super::file_position(&streams, 5), Some(2));
        assert_eq!(super::file_position(&streams, 9), None);
    }
}
