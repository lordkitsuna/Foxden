//! `MatroskaTrack`: a `TrackEntry` with ffmpeg's defaults for missing
//! elements (`matroska_track` syntax in `matroskadec.c`).

use crate::ProbeError;
use crate::matroska::content_encoding::ContentEncoding;
use crate::matroska::element;
use crate::matroska::element::Element;
use crate::matroska::ids;

/// `TrackType` values.
pub const TYPE_VIDEO: u64 = 1;
pub const TYPE_AUDIO: u64 = 2;
pub const TYPE_SUBTITLE: u64 = 0x11;
pub const TYPE_METADATA: u64 = 0x21;

/// The `Video` element's fields the probe reads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoFields {
    pub pixel_width: u64,
    pub pixel_height: u64,
    pub frame_rate: f64,
    pub colour_space: Option<[u8; 4]>,
    pub stereo_mode: Option<u64>,
    pub alpha_mode: u64,
    /// `None` when absent (ffmpeg's -1), then the cropped size in pixels.
    pub display_width: Option<u64>,
    pub display_height: Option<u64>,
    pub display_unit: u64,
    /// Top, bottom, left, right.
    pub crop: [u64; 4],
    /// 0 undetermined, 1 interlaced, 2 progressive.
    pub flag_interlaced: u64,
    /// `FieldOrder`, 2 (undetermined) when absent.
    pub field_order: u64,
    /// The last `Colour` element's fields, when there is one.
    pub colour: Option<ColourFields>,
}

/// A `Colour` element's fields, with ffmpeg's defaults (2, unspecified;
/// range 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColourFields {
    pub matrix: u64,
    pub range: u64,
    pub transfer: u64,
    pub primaries: u64,
}

/// The `Audio` element's fields.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioFields {
    pub sampling_frequency: f64,
    /// 0 when absent (then the sampling frequency is used).
    pub output_sampling_frequency: f64,
    pub channels: u64,
    pub bit_depth: u64,
}

impl Default for AudioFields {
    fn default() -> Self {
        Self {
            sampling_frequency: 8000.0,
            output_sampling_frequency: 0.0,
            channels: 1,
            bit_depth: 0,
        }
    }
}

/// The track flags ffmpeg maps to dispositions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one per Matroska flag")]
pub struct TrackFlags {
    pub default: bool,
    pub forced: bool,
    pub commentary: bool,
    pub hearing_impaired: bool,
    pub visual_impaired: bool,
    pub text_descriptions: bool,
    /// `FlagOriginal` when present: original or dub.
    pub original: Option<bool>,
}

/// One `TrackEntry`.
#[derive(Debug, Clone, PartialEq)]
pub struct MatroskaTrack {
    pub number: u64,
    pub uid: u64,
    pub kind: u64,
    pub codec_id: Option<String>,
    pub codec_private: Vec<u8>,
    /// Nanoseconds.
    pub codec_delay: u64,
    pub language: String,
    pub name: Option<String>,
    /// Nanoseconds per frame; 0 when absent.
    pub default_duration: u64,
    pub time_scale: f64,
    pub flags: TrackFlags,
    pub video: VideoFields,
    pub audio: AudioFields,
    /// `ContentEncodings` present: block data may be compressed or
    /// encrypted.
    pub has_encodings: bool,
    /// How the frames are stored.
    pub content_encoding: ContentEncoding,
    /// `BlockAdditionMapping`s: `BlockAddIDType` (0 when absent) and
    /// `BlockAddIDExtraData`.
    pub block_additions: Vec<(u64, Vec<u8>)>,
}

impl MatroskaTrack {
    /// Parses a `TrackEntry`'s data.
    ///
    /// # Errors
    /// A child element is invalid.
    pub fn parse(data: &[u8]) -> Result<Self, ProbeError> {
        let children = element::elements(data)?;
        let number = |id, default| element::last(&children, id).map_or(default, element::unsigned);
        let video = element::last(&children, ids::VIDEO)
            .map(|data| element::elements(data).map(|video| video_fields(&video)))
            .transpose()?
            .unwrap_or_default();
        let audio = element::last(&children, ids::AUDIO)
            .map(|data| element::elements(data).map(|audio| audio_fields(&audio)))
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            number: number(ids::TRACK_NUMBER, 0),
            uid: number(ids::TRACK_UID, 0),
            kind: number(ids::TRACK_TYPE, 0),
            codec_id: element::last(&children, ids::CODEC_ID).map(element::text),
            codec_private: element::last(&children, ids::CODEC_PRIVATE)
                .unwrap_or_default()
                .to_vec(),
            codec_delay: number(ids::CODEC_DELAY, 0),
            language: element::last(&children, ids::LANGUAGE)
                .map_or_else(|| "eng".to_owned(), element::text),
            name: element::last(&children, ids::NAME).map(element::text),
            default_duration: number(ids::DEFAULT_DURATION, 0),
            time_scale: element::last(&children, ids::TRACK_TIMESTAMP_SCALE)
                .map_or(1.0, element::float),
            flags: TrackFlags {
                default: number(ids::FLAG_DEFAULT, 1) != 0,
                forced: number(ids::FLAG_FORCED, 0) != 0,
                commentary: number(ids::FLAG_COMMENTARY, 0) != 0,
                hearing_impaired: number(ids::FLAG_HEARING_IMPAIRED, 0) != 0,
                visual_impaired: number(ids::FLAG_VISUAL_IMPAIRED, 0) != 0,
                text_descriptions: number(ids::FLAG_TEXT_DESCRIPTIONS, 0) != 0,
                original: element::child(&children, ids::FLAG_ORIGINAL)
                    .map(|data| element::unsigned(data) != 0),
            },
            video,
            audio,
            has_encodings: element::last(&children, ids::CONTENT_ENCODINGS).is_some(),
            content_encoding: ContentEncoding::of_track(&children)?,
            block_additions: block_additions(&children)?,
        })
    }
}

fn block_additions(children: &[Element<'_>]) -> Result<Vec<(u64, Vec<u8>)>, ProbeError> {
    let mut mappings = Vec::new();
    for mapping in children
        .iter()
        .filter(|child| child.id == ids::BLOCK_ADDITION_MAPPING)
    {
        let fields = element::elements(mapping.data)?;
        mappings.push((
            element::last(&fields, ids::BLOCK_ADD_ID_TYPE).map_or(0, element::unsigned),
            element::last(&fields, ids::BLOCK_ADD_ID_EXTRA_DATA)
                .unwrap_or_default()
                .to_vec(),
        ));
    }
    Ok(mappings)
}

fn video_fields(children: &[Element<'_>]) -> VideoFields {
    let number = |id| element::last(children, id).map(element::unsigned);
    VideoFields {
        pixel_width: number(ids::PIXEL_WIDTH).unwrap_or(0),
        pixel_height: number(ids::PIXEL_HEIGHT).unwrap_or(0),
        frame_rate: element::last(children, ids::FRAME_RATE).map_or(0.0, element::float),
        colour_space: element::last(children, ids::COLOUR_SPACE)
            .and_then(|data| <[u8; 4]>::try_from(data).ok()),
        stereo_mode: number(ids::STEREO_MODE),
        alpha_mode: number(ids::ALPHA_MODE).unwrap_or(0),
        display_width: number(ids::DISPLAY_WIDTH),
        display_height: number(ids::DISPLAY_HEIGHT),
        display_unit: number(ids::DISPLAY_UNIT).unwrap_or(0),
        crop: [
            ids::PIXEL_CROP_TOP,
            ids::PIXEL_CROP_BOTTOM,
            ids::PIXEL_CROP_LEFT,
            ids::PIXEL_CROP_RIGHT,
        ]
        .map(|id| number(id).unwrap_or(0)),
        flag_interlaced: number(ids::FLAG_INTERLACED).unwrap_or(0),
        field_order: number(ids::FIELD_ORDER).unwrap_or(2),
        colour: element::last(children, ids::COLOUR)
            .and_then(|data| element::elements(data).ok())
            .map(|colour| {
                let number =
                    |id, default| element::last(&colour, id).map_or(default, element::unsigned);
                ColourFields {
                    matrix: number(ids::MATRIX_COEFFICIENTS, 2),
                    range: number(ids::RANGE, 0),
                    transfer: number(ids::TRANSFER_CHARACTERISTICS, 2),
                    primaries: number(ids::PRIMARIES, 2),
                }
            }),
    }
}

fn audio_fields(children: &[Element<'_>]) -> AudioFields {
    let defaults = AudioFields::default();
    AudioFields {
        sampling_frequency: element::last(children, ids::SAMPLING_FREQUENCY)
            .map_or(defaults.sampling_frequency, element::float),
        output_sampling_frequency: element::last(children, ids::OUTPUT_SAMPLING_FREQUENCY)
            .map_or(0.0, element::float),
        channels: element::last(children, ids::CHANNELS)
            .map_or(defaults.channels, element::unsigned),
        bit_depth: element::last(children, ids::BIT_DEPTH).map_or(0, element::unsigned),
    }
}
