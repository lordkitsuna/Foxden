//! `SourceStream`: the GPU path's source video, H.264, HEVC, AV1 or
//! VP9, as one sequence of decode and output events.

use foxden_gpu::DecodeError;
use foxden_gpu::FilmGrain;
use foxden_gpu::HdrMetadata;
use foxden_gpu::VisibleRect;
use foxden_gpu::av1;
use foxden_gpu::av1::Av1Picture;
use foxden_gpu::av1::Av1Stream;
use foxden_gpu::h264;
use foxden_gpu::h264::DpbSlot;
use foxden_gpu::h264::H264Picture;
use foxden_gpu::h264::H264Stream;
use foxden_gpu::hevc;
use foxden_gpu::hevc::HevcPicture;
use foxden_gpu::hevc::HevcStream;
use foxden_gpu::vp9;
use foxden_gpu::vp9::Vp9Picture;
use foxden_gpu::vp9::Vp9Stream;

/// The stream state of the source's codec.
pub(crate) enum SourceStream {
    H264(Box<H264Stream>),
    Hevc(Box<HevcStream>),
    Av1(Box<Av1Stream>),
    Vp9(Box<Vp9Stream>),
}

/// One picture to decode.
pub(crate) enum SourcePicture {
    H264(Box<H264Picture>),
    Hevc(Box<HevcPicture>),
    Av1(Box<Av1Picture>),
    Vp9(Box<Vp9Picture>),
}

/// What the stream asks for next.
pub(crate) enum SourceEvent {
    Decode(SourcePicture),
    /// The picture in `slot` is shown; `timestamp` came with its data.
    Output {
        slot: DpbSlot,
        timestamp: u64,
        /// The film grain to add (AV1).
        film_grain: Option<Box<FilmGrain>>,
    },
}

impl SourceStream {
    /// The stream state for `codec` (`h264`, `hevc`, `av1` or `vp9`).
    pub(crate) fn from_codec(codec: &str) -> Option<Self> {
        match codec {
            "h264" => Some(Self::H264(Box::new(H264Stream::new()))),
            "hevc" => Some(Self::Hevc(Box::new(HevcStream::new()))),
            "av1" => Some(Self::Av1(Box::new(Av1Stream::new()))),
            "vp9" => Some(Self::Vp9(Box::new(Vp9Stream::new()))),
            _ => None,
        }
    }

    pub(crate) fn push(&mut self, timestamp: u64, data: &[u8]) -> Result<(), DecodeError> {
        match self {
            Self::H264(stream) => stream.push(timestamp, data),
            Self::Hevc(stream) => stream.push(timestamp, data),
            Self::Av1(stream) => stream.push(timestamp, data),
            Self::Vp9(stream) => stream.push(timestamp, data),
        }
    }

    pub(crate) fn finish(&mut self) -> Result<(), DecodeError> {
        match self {
            Self::H264(stream) => stream.finish(),
            Self::Hevc(stream) => stream.finish(),
            Self::Av1(stream) => stream.finish(),
            Self::Vp9(stream) => stream.finish(),
        }
    }

    /// The DPB slots the current sequence needs: the last one pushed. AV1
    /// and VP9 need the same in every sequence; H.264 and HEVC pictures
    /// carry their own (`SourcePicture::slot_count`).
    pub(crate) fn slot_count(&self) -> Option<usize> {
        match self {
            Self::H264(stream) => stream.slot_count(),
            Self::Hevc(stream) => stream.slot_count(),
            Self::Av1(stream) => stream.slot_count(),
            Self::Vp9(stream) => stream.slot_count(),
        }
    }

    pub(crate) fn next_event(&mut self) -> Option<SourceEvent> {
        match self {
            Self::H264(stream) => stream.next_event().map(|event| match event {
                h264::StreamEvent::Decode(picture) => {
                    SourceEvent::Decode(SourcePicture::H264(Box::new(picture)))
                }
                h264::StreamEvent::Output {
                    slot, timestamp, ..
                } => SourceEvent::Output {
                    slot,
                    timestamp,
                    film_grain: None,
                },
            }),
            Self::Hevc(stream) => stream.next_event().map(|event| match event {
                hevc::StreamEvent::Decode(picture) => {
                    SourceEvent::Decode(SourcePicture::Hevc(picture))
                }
                hevc::StreamEvent::Output {
                    slot, timestamp, ..
                } => SourceEvent::Output {
                    slot,
                    timestamp,
                    film_grain: None,
                },
            }),
            Self::Av1(stream) => stream.next_event().map(|event| match event {
                av1::StreamEvent::Decode(picture) => {
                    SourceEvent::Decode(SourcePicture::Av1(picture))
                }
                av1::StreamEvent::Output {
                    slot,
                    timestamp,
                    film_grain,
                    ..
                } => SourceEvent::Output {
                    slot,
                    timestamp,
                    film_grain,
                },
            }),
            Self::Vp9(stream) => stream.next_event().map(|event| match event {
                vp9::StreamEvent::Decode(picture) => {
                    SourceEvent::Decode(SourcePicture::Vp9(picture))
                }
                vp9::StreamEvent::Output {
                    slot, timestamp, ..
                } => SourceEvent::Output {
                    slot,
                    timestamp,
                    film_grain: None,
                },
            }),
        }
    }
}

impl SourcePicture {
    /// The DPB slots the picture's sequence needs, for H.264 and HEVC,
    /// whose sequences size their own DPB: a segment can hold pictures of
    /// two sequences, and the stream only knows the last one's. `None`
    /// for AV1 and VP9, whose count is the stream's in every sequence.
    pub(crate) fn slot_count(&self) -> Option<usize> {
        match self {
            Self::H264(picture) => Some(picture.slot_count),
            Self::Hevc(picture) => Some(picture.slot_count),
            Self::Av1(_) | Self::Vp9(_) => None,
        }
    }

    /// The HDR10 metadata the stream gave (none for H.264 and VP9).
    pub(crate) fn hdr(&self) -> HdrMetadata {
        match self {
            Self::H264(_) | Self::Vp9(_) => HdrMetadata::default(),
            Self::Hevc(picture) => picture.hdr,
            Self::Av1(picture) => picture.hdr,
        }
    }

    /// The part of the picture its SPS shows (the whole frame for AV1 and
    /// VP9, as ffmpeg outputs them).
    pub(crate) fn visible_rect(&self) -> VisibleRect {
        match self {
            Self::H264(picture) => {
                // cros-codecs' `visible_rectangle` gives the size as `max`
                // and does not check the offsets: computed here instead.
                let sps = picture.sps();
                let chroma_array_type = if sps.separate_colour_plane_flag {
                    0
                } else {
                    sps.chroma_format_idc
                };
                let field_factor = 2 - u32::from(sps.frame_mbs_only_flag);
                let unit = match chroma_array_type {
                    1 => CropUnit {
                        x: 2,
                        y: 2 * field_factor,
                    },
                    2 => CropUnit {
                        x: 2,
                        y: field_factor,
                    },
                    _ => CropUnit {
                        x: 1,
                        y: field_factor,
                    },
                };
                let crop = Crop {
                    left: sps.frame_crop_left_offset,
                    right: sps.frame_crop_right_offset,
                    top: sps.frame_crop_top_offset,
                    bottom: sps.frame_crop_bottom_offset,
                };
                let crop = if sps.frame_cropping_flag {
                    crop
                } else {
                    Crop::NONE
                };
                cropped(sps.width(), sps.height(), unit, crop)
            }
            Self::Hevc(picture) => {
                let sps = picture.sps();
                let unit = match sps.chroma_array_type {
                    1 => CropUnit { x: 2, y: 2 },
                    2 => CropUnit { x: 2, y: 1 },
                    _ => CropUnit { x: 1, y: 1 },
                };
                let crop = Crop {
                    left: sps.conf_win_left_offset,
                    right: sps.conf_win_right_offset,
                    top: sps.conf_win_top_offset,
                    bottom: sps.conf_win_bottom_offset,
                };
                let crop = if sps.conformance_window_flag {
                    crop
                } else {
                    Crop::NONE
                };
                cropped(u32::from(sps.width()), u32::from(sps.height()), unit, crop)
            }
            Self::Av1(picture) => {
                let header = picture.header();
                VisibleRect {
                    left: 0,
                    top: 0,
                    width: header.upscaled_width,
                    height: header.frame_height,
                }
            }
            Self::Vp9(picture) => VisibleRect {
                left: 0,
                top: 0,
                width: picture.header.width,
                height: picture.header.height,
            },
        }
    }
}

/// The samples one crop offset stands for, across and down.
#[derive(Clone, Copy, Debug)]
struct CropUnit {
    x: u32,
    y: u32,
}

/// A stream's crop offsets, in [`CropUnit`]s.
#[derive(Clone, Copy, Debug)]
struct Crop {
    left: u32,
    right: u32,
    top: u32,
    bottom: u32,
}

impl Crop {
    const NONE: Self = Self {
        left: 0,
        right: 0,
        top: 0,
        bottom: 0,
    };
}

/// The visible part of one side of a frame: where it starts and its size.
#[derive(Clone, Copy, Debug)]
struct Span {
    start: u32,
    length: u32,
}

impl Span {
    /// `size` samples less `before` and `after` units of `unit` samples;
    /// `None` when that leaves nothing.
    fn inside(size: u32, unit: u32, before: u32, after: u32) -> Option<Self> {
        let start = before.checked_mul(unit)?;
        let end = after.checked_mul(unit)?;
        let length = size.checked_sub(start)?.checked_sub(end)?;
        (length > 0).then_some(Self { start, length })
    }
}

/// The `width` by `height` frame less `crop`: the whole frame when the
/// offsets leave nothing (ffmpeg ignores such cropping too).
fn cropped(width: u32, height: u32, unit: CropUnit, crop: Crop) -> VisibleRect {
    let across = Span::inside(width, unit.x, crop.left, crop.right);
    let down = Span::inside(height, unit.y, crop.top, crop.bottom);
    match (across, down) {
        (Some(across), Some(down)) => VisibleRect {
            left: across.start,
            top: down.start,
            width: across.length,
            height: down.length,
        },
        _ => VisibleRect {
            left: 0,
            top: 0,
            width,
            height,
        },
    }
}

#[cfg(test)]
mod crop_tests {
    use super::Crop;
    use super::CropUnit;

    #[test]
    fn the_crop_offsets_are_taken_once() {
        // 1920x1088 coded, 8 rows off the bottom, 4:2:0.
        let unit = CropUnit { x: 2, y: 2 };
        let crop = Crop {
            bottom: 4,
            left: 2,
            ..Crop::NONE
        };
        let rect = super::cropped(1920, 1088, unit, crop);
        assert_eq!(
            (rect.left, rect.top, rect.width, rect.height),
            (4, 0, 1916, 1080)
        );
    }

    #[test]
    fn impossible_offsets_keep_the_whole_frame() {
        let unit = CropUnit { x: 2, y: 2 };
        let crop = Crop {
            right: u32::MAX / 2 + 1,
            ..Crop::NONE
        };
        let rect = super::cropped(64, 64, unit, crop);
        assert_eq!((rect.width, rect.height), (64, 64));
    }
}
