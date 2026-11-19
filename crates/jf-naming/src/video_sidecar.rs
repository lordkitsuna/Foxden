//! `VideoSidecar`: metadata files that belong to one video file.

use crate::extensions;
use crate::folder_sidecar::strip_prefix_ignore_case;
use crate::image_kind::ImageKind;
use crate::subtitle_sidecar::SubtitleSidecar;

/// A sidecar named after a video's stem (docs/arr-layout.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoSidecar {
    /// `<stem>.nfo`.
    Nfo,
    /// `<stem>-thumb.jpg`, `<stem>-poster.jpg`, ...
    Image(ImageKind),
    /// `<stem>[.<parts>].<subtitle ext>`.
    Subtitle(SubtitleSidecar),
}

/// A sidecar and the stem of the video it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedSidecar<'stem> {
    /// The owning video's file stem.
    pub video_stem: &'stem str,
    /// What the sidecar is.
    pub sidecar: VideoSidecar,
}

impl VideoSidecar {
    /// Classifies `file_name` as a sidecar of the video whose file stem is
    /// `video_stem` (stem compared case-insensitively).
    #[must_use]
    pub fn from_file_name(file_name: &str, video_stem: &str) -> Option<Self> {
        let rest = strip_prefix_ignore_case(file_name, video_stem)?;
        if rest.eq_ignore_ascii_case(".nfo") {
            return Some(Self::Nfo);
        }
        if let Some(image) = rest.strip_prefix('-')
            && extensions::is_image(image)
        {
            let kind = extensions::stem(image).parse::<ImageKind>().ok()?;
            return Some(Self::Image(kind));
        }
        let middle = rest.strip_prefix('.')?;
        if !extensions::is_subtitle(file_name) {
            return None;
        }
        let suffix = match middle.rsplit_once('.') {
            Some((suffix, _extension)) => suffix,
            None => "",
        };
        Some(Self::Subtitle(SubtitleSidecar::from_suffix(suffix)))
    }

    /// Finds the video among `video_stems` that `file_name` belongs to; the
    /// longest matching stem wins (`Ep 1.en.srt` vs `Ep 1.en`).
    #[must_use]
    pub fn owner<'stem>(
        file_name: &str,
        video_stems: &[&'stem str],
    ) -> Option<OwnedSidecar<'stem>> {
        let mut best: Option<OwnedSidecar<'stem>> = None;
        for &video_stem in video_stems {
            if best
                .as_ref()
                .is_some_and(|found| found.video_stem.len() >= video_stem.len())
            {
                continue;
            }
            if let Some(sidecar) = Self::from_file_name(file_name, video_stem) {
                best = Some(OwnedSidecar {
                    video_stem,
                    sidecar,
                });
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subtitle_sidecar::SubtitleTag;

    const EPISODE: &str = "S01E01 Episode Title";

    #[test]
    fn nfo_and_images() {
        assert_eq!(
            VideoSidecar::from_file_name("S01E01 Episode Title.nfo", EPISODE),
            Some(VideoSidecar::Nfo)
        );
        assert_eq!(
            VideoSidecar::from_file_name("S01E01 Episode Title-thumb.jpg", EPISODE),
            Some(VideoSidecar::Image(ImageKind::Thumb))
        );
        assert_eq!(
            VideoSidecar::from_file_name(
                "Ant-Man and the Wasp (2018)-poster.png",
                "Ant-Man and the Wasp (2018)"
            ),
            Some(VideoSidecar::Image(ImageKind::Poster))
        );
        assert_eq!(
            VideoSidecar::from_file_name("S01E02 Other.nfo", EPISODE),
            None
        );
        assert_eq!(
            VideoSidecar::from_file_name("S01E01 Episode Title.mkv", EPISODE),
            None
        );
    }

    #[test]
    fn subtitles() {
        let Some(VideoSidecar::Subtitle(subtitle)) =
            VideoSidecar::from_file_name("S01E01 Episode Title.en.forced.srt", EPISODE)
        else {
            panic!("expected a subtitle");
        };
        assert_eq!(subtitle.language.as_deref(), Some("en"));
        assert_eq!(subtitle.tags, [SubtitleTag::Forced]);
        assert_eq!(
            VideoSidecar::from_file_name("S01E01 Episode Title.srt", EPISODE),
            Some(VideoSidecar::Subtitle(SubtitleSidecar::default()))
        );
    }

    #[test]
    fn longest_stem_owns_the_sidecar() {
        let stems = ["Movie", "Movie.Extended"];
        let owned = VideoSidecar::owner("Movie.Extended.en.srt", &stems).unwrap();
        assert_eq!(owned.video_stem, "Movie.Extended");
        assert!(VideoSidecar::owner("Other.en.srt", &stems).is_none());
    }
}
