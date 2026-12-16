//! `NormalizeFormat`: ffprobe's format names as Jellyfin's container
//! names.

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::ordinal_ignore_case;

const WEBM_VIDEO: [&str; 3] = ["av1", "vp8", "vp9"];
const WEBM_AUDIO: [&str; 2] = ["opus", "vorbis"];

/// The container name: each comma-separated format renamed (`mpegvideo`
/// → `mpeg`, `mpegts` → `ts`, `matroska` → `mkv`), and `webm` dropped
/// unless every stream is WebM video or audio.
#[must_use]
pub fn container_name(format: &str, streams: &[MediaStream]) -> Option<String> {
    if format.trim().is_empty() {
        return None;
    }
    let mut names = Vec::new();
    for name in format.split(',') {
        let renamed = if ordinal_ignore_case::eq(name, "mpegvideo") {
            "mpeg"
        } else if ordinal_ignore_case::eq(name, "mpegts") {
            "ts"
        } else if ordinal_ignore_case::eq(name, "matroska") {
            "mkv"
        } else if ordinal_ignore_case::eq(name, "webm") && !webm_compatible(streams) {
            ""
        } else {
            name
        };
        if !renamed.is_empty() {
            names.push(renamed);
        }
    }
    Some(names.join(","))
}

fn webm_compatible(streams: &[MediaStream]) -> bool {
    let listed = |codec: Option<&str>, codecs: &[&str]| {
        codec.is_some_and(|codec| {
            codecs
                .iter()
                .any(|listed| ordinal_ignore_case::eq(listed, codec))
        })
    };
    streams.iter().all(|stream| match stream.kind {
        MediaStreamType::Video => listed(stream.codec.as_deref(), &WEBM_VIDEO),
        MediaStreamType::Audio => listed(stream.codec.as_deref(), &WEBM_AUDIO),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(kind: MediaStreamType, codec: &str) -> MediaStream {
        let mut stream = MediaStream::new(0, kind);
        stream.codec = Some(codec.to_owned());
        stream
    }

    #[test]
    fn names() {
        let webm = [
            stream(MediaStreamType::Video, "vp9"),
            stream(MediaStreamType::Audio, "opus"),
        ];
        assert_eq!(
            container_name("matroska,webm", &webm).as_deref(),
            Some("mkv,webm")
        );
        let mkv = [stream(MediaStreamType::Video, "h264")];
        assert_eq!(
            container_name("matroska,webm", &mkv).as_deref(),
            Some("mkv")
        );
        let subtitled = [
            stream(MediaStreamType::Video, "vp9"),
            stream(MediaStreamType::Subtitle, "webvtt"),
        ];
        assert_eq!(
            container_name("matroska,webm", &subtitled).as_deref(),
            Some("mkv")
        );
        assert_eq!(container_name("mpegts", &[]).as_deref(), Some("ts"));
        assert_eq!(
            container_name("mov,mp4,m4a,3gp,3g2,mj2", &[]).as_deref(),
            Some("mov,mp4,m4a,3gp,3g2,mj2")
        );
        assert_eq!(container_name(" ", &[]), None);
    }
}
