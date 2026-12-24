//! `BurntSubtitles`: what the GPU path draws over the video it encodes
//! (ADR 0057): a picture subtitle stream's pictures placed by
//! `SubtitleScaling`, or a text subtitle's script drawn by foxden-ass over
//! the output frame, as ffmpeg's `subtitles=` draws it last in the chain.

use std::fmt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;

use foxden_ass::AssRasterizer;
use foxden_ass::AssScript;
use foxden_ass::FontFaces;
use foxden_ass::RasterFonts;
use foxden_core::MediaStream;
use foxden_gpu::EncodeSettings;
use foxden_probe::ProbeResult;
use foxden_probe::Rational;

use crate::remux_error::RemuxError;
use crate::remux_source::RemuxSource;
use crate::subtitle_scaling::SubtitleScaling;
use crate::subtitles::burn_in_script::BurnInScript;
use crate::subtitles::subtitle_extraction;
use crate::subtitles::subtitle_timeline::PictureSubtitleCodec;
use crate::subtitles::subtitle_timeline::SubtitleTimeline;

/// A subtitle burnt into the video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubtitleBurnIn {
    /// A picture subtitle stream of the source.
    Picture {
        /// Its ffprobe index.
        stream: usize,
        /// How its canvas is scaled to the output.
        scaling: SubtitleScaling,
    },
    /// A text subtitle, drawn with the system's fonts and the folder's.
    Text {
        script: BurnInScript,
        /// The media's attachment folder (`fontsdir`).
        fonts: PathBuf,
    },
}

/// A subtitle to burn in with what drawing it needs loaded: a text
/// subtitle's fonts, read once for all the transcodes of a playback
/// (cloning shares the font data).
#[derive(Debug, Clone)]
pub enum LoadedBurnIn {
    /// A picture subtitle stream of the source.
    Picture {
        /// Its ffprobe index.
        stream: usize,
        /// How its canvas is scaled to the output.
        scaling: SubtitleScaling,
    },
    /// A text subtitle and the faces it is drawn with.
    Text {
        script: BurnInScript,
        faces: FontFaces,
    },
}

impl LoadedBurnIn {
    /// `burn_in` with its fonts loaded: the system's and every font file
    /// in its folder (slow: each font file's tables are read).
    #[must_use]
    pub fn load(burn_in: SubtitleBurnIn) -> Self {
        match burn_in {
            SubtitleBurnIn::Picture { stream, scaling } => Self::Picture { stream, scaling },
            SubtitleBurnIn::Text { script, fonts } => Self::Text {
                script,
                faces: load_fonts(&fonts),
            },
        }
    }
}

/// The subtitle burnt in.
#[derive(Debug)]
pub enum BurntSubtitles {
    /// A picture subtitle stream's pictures.
    Pictures(Box<PictureSubtitles>),
    /// A text subtitle's script.
    Text(Box<TextSubtitles>),
}

impl BurntSubtitles {
    /// `burn_in` over video stream `video` of `source`, encoded as
    /// `settings` says.
    ///
    /// # Errors
    /// As `PictureSubtitles::open` and `TextSubtitles::open`.
    pub fn open(
        burn_in: &LoadedBurnIn,
        source: &RemuxSource,
        probe: &ProbeResult,
        video: usize,
        settings: &EncodeSettings,
    ) -> Result<Self, RemuxError> {
        Ok(match burn_in {
            LoadedBurnIn::Picture { stream, scaling } => Self::Pictures(Box::new(
                PictureSubtitles::open(source, probe, video, *stream, *scaling)?,
            )),
            LoadedBurnIn::Text { script, faces } => Self::Text(Box::new(TextSubtitles::open(
                script,
                faces.clone(),
                settings.width,
                settings.height,
            )?)),
        })
    }
}

/// A picture subtitle stream's pictures so far and where they go.
#[derive(Debug)]
pub struct PictureSubtitles {
    /// The subtitle stream's ffprobe index.
    pub stream: usize,
    /// Its pictures decoded so far, with their times.
    pub timeline: SubtitleTimeline,
    /// How its canvas is scaled to the output.
    pub scaling: SubtitleScaling,
    /// ffmpeg's `sub2video` canvas width: the subtitle stream's, or the
    /// video's when it has none.
    pub canvas_width: u32,
    /// The canvas height, likewise.
    pub canvas_height: u32,
}

/// A text subtitle drawn over the output frame.
pub struct TextSubtitles {
    /// Draws the script at each frame's time.
    pub rasterizer: AssRasterizer,
}

impl fmt::Debug for TextSubtitles {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextSubtitles")
            .finish_non_exhaustive()
    }
}

impl PictureSubtitles {
    /// Subtitle stream `stream` of `source`, over video stream `video`,
    /// scaled as `scaling` says.
    ///
    /// # Errors
    /// The stream is not a picture subtitle decoded natively, or cannot
    /// be read.
    pub fn open(
        source: &RemuxSource,
        probe: &ProbeResult,
        video: usize,
        stream: usize,
        scaling: SubtitleScaling,
    ) -> Result<Self, RemuxError> {
        let probed = probe.streams.get(stream).ok_or(RemuxError::NoStreams)?;
        let codec_name = probed.codec_name.as_deref().unwrap_or_default();
        let codec = PictureSubtitleCodec::from_name(codec_name)
            .ok_or_else(|| RemuxError::UnsupportedCodec(codec_name.to_owned()))?;
        let demuxed = source
            .demux_stream(stream)
            .ok_or_else(|| RemuxError::read(format!("subtitle stream {stream}")))?;
        let timeline = SubtitleTimeline::new(codec, &demuxed.codec_private, demuxed.time_base)
            .ok_or_else(|| RemuxError::MissingConfig(codec_name.to_owned()))?;
        let video = probe.streams.get(video).ok_or(RemuxError::NoStreams)?;
        let (canvas_width, canvas_height) = match (probed.width, probed.height) {
            (Some(width), Some(height)) if width > 0 && height > 0 => (width, height),
            _ => (video.width.unwrap_or(0), video.height.unwrap_or(0)),
        };
        Ok(Self {
            stream,
            timeline,
            scaling,
            canvas_width,
            canvas_height,
        })
    }
}

impl TextSubtitles {
    /// `script` drawn over a `width` by `height` output with `faces`.
    ///
    /// # Errors
    /// The output has no size.
    pub fn open(
        script: &BurnInScript,
        faces: FontFaces,
        width: u32,
        height: u32,
    ) -> Result<Self, RemuxError> {
        if width == 0 || height == 0 {
            return Err(RemuxError::Gpu(
                "the subtitle has no frame to be drawn on".to_owned(),
            ));
        }
        let script = AssScript::parse(script.as_str());
        Ok(Self {
            rasterizer: AssRasterizer::new(&script, width, height, RasterFonts::from_faces(faces)),
        })
    }
}

/// The system's fonts and the font files in `fonts` (the media's
/// attachments, `fontsdir`).
fn load_fonts(fonts: &Path) -> FontFaces {
    let mut faces = FontFaces::system();
    // Like libass's `fontsdir`, every file the folder holds; those that
    // are not fonts are skipped, as are unfinished extractions. Each
    // playback holds its fonts (once, shared by its lanes): up to
    // `MAX_FONT_BYTES` of them.
    let mut loaded: u64 = 0;
    if let Ok(entries) = std::fs::read_dir(fonts) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "partial")
            {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() || loaded + metadata.len() > MAX_FONT_BYTES {
                if metadata.is_file() {
                    tracing::warn!(font = %path.display(), "fonts past the burn-in limit are left out");
                }
                continue;
            }
            if let Ok(data) = std::fs::read(&path) {
                loaded += u64::try_from(data.len()).unwrap_or(u64::MAX);
                faces.add_font(data);
            }
        }
    }
    faces
}

/// The most font data one burn-in loads (an anime release's attached CJK
/// fonts can be tens of megabytes each; more than this is not a script's
/// set of faces but a font collection).
const MAX_FONT_BYTES: u64 = 256 * 1024 * 1024;

/// The moment (seconds) ffmpeg's `subtitles=` asks libass for at a
/// frame's `pts` in `time_base`: whole milliseconds, truncated.
#[must_use]
pub fn text_time(pts: i64, time_base: Rational) -> f64 {
    let milliseconds = (i128::from(pts) * i128::from(time_base.num) * 1000)
        .checked_div(i128::from(time_base.den))
        .unwrap_or(0);
    let milliseconds = i64::try_from(milliseconds).unwrap_or(i64::MAX);
    #[expect(
        clippy::cast_precision_loss,
        reason = "milliseconds of a video fit 53 bits"
    )]
    let seconds = milliseconds as f64 / 1000.0;
    seconds
}

/// Why a text `subtitle` cannot be burnt in on the GPU, if so: its file
/// must be one `BurnInScript` reads (embedded tracks and `.mks` sidecars
/// are extracted as ASS or SubRip), and the system must have fonts.
///
/// # Errors
/// Why it cannot.
pub fn check_text(subtitle: &MediaStream) -> Result<(), String> {
    let codec = subtitle.codec.as_deref().unwrap_or_default();
    let sidecar = subtitle
        .path
        .as_deref()
        .filter(|path| subtitle.is_external && !path.to_ascii_lowercase().ends_with(".mks"));
    let readable = match sidecar {
        Some(path) => Path::new(path)
            .extension()
            .is_some_and(|extension| BurnInScript::reads(&extension.to_string_lossy())),
        None => subtitle_extraction::supports(codec),
    };
    if !readable {
        return Err(format!("the {codec} subtitle is burnt in"));
    }
    if !system_has_fonts() {
        return Err("there are no fonts to burn the subtitle in with".to_owned());
    }
    Ok(())
}

/// Whether the system has fonts (looked for once).
fn system_has_fonts() -> bool {
    static HAS_FONTS: OnceLock<bool> = OnceLock::new();
    *HAS_FONTS.get_or_init(|| RasterFonts::new().has_fonts())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_times_are_truncated_milliseconds() {
        let time_base = Rational {
            num: 1,
            den: 90_000,
        };
        assert!((text_time(90_089, time_base) - 1.0).abs() < 1e-9);
        assert!((text_time(90_090, time_base) - 1.001).abs() < 1e-9);
        let matroska = Rational { num: 1, den: 1000 };
        assert!((text_time(41_708, matroska) - 41.708).abs() < 1e-9);
        assert!((text_time(5, Rational { num: 1, den: 0 })).abs() < 1e-9);
    }
}
