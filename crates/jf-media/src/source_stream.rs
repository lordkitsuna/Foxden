//! `SourceStream`: the GPU path's source video, H.264 or HEVC, as one
//! sequence of decode and output events.

use jf_gpu::DecodeError;
use jf_gpu::HdrMetadata;
use jf_gpu::VisibleRect;
use jf_gpu::h264;
use jf_gpu::h264::DpbSlot;
use jf_gpu::h264::H264Picture;
use jf_gpu::h264::H264Stream;
use jf_gpu::hevc;
use jf_gpu::hevc::HevcPicture;
use jf_gpu::hevc::HevcStream;

/// The stream state of the source's codec.
pub(crate) enum SourceStream {
    H264(Box<H264Stream>),
    Hevc(Box<HevcStream>),
}

/// One picture to decode.
pub(crate) enum SourcePicture {
    H264(Box<H264Picture>),
    Hevc(Box<HevcPicture>),
}

/// What the stream asks for next.
pub(crate) enum SourceEvent {
    Decode(SourcePicture),
    /// The picture in `slot` is shown; `timestamp` came with its data.
    Output {
        slot: DpbSlot,
        timestamp: u64,
    },
}

impl SourceStream {
    /// The stream state for `codec` (`h264` or `hevc`).
    pub(crate) fn from_codec(codec: &str) -> Option<Self> {
        match codec {
            "h264" => Some(Self::H264(Box::new(H264Stream::new()))),
            "hevc" => Some(Self::Hevc(Box::new(HevcStream::new()))),
            _ => None,
        }
    }

    pub(crate) fn push(&mut self, timestamp: u64, data: &[u8]) -> Result<(), DecodeError> {
        match self {
            Self::H264(stream) => stream.push(timestamp, data),
            Self::Hevc(stream) => stream.push(timestamp, data),
        }
    }

    pub(crate) fn finish(&mut self) -> Result<(), DecodeError> {
        match self {
            Self::H264(stream) => stream.finish(),
            Self::Hevc(stream) => stream.finish(),
        }
    }

    /// The DPB slots the current sequence needs.
    pub(crate) fn slot_count(&self) -> Option<usize> {
        match self {
            Self::H264(stream) => stream.slot_count(),
            Self::Hevc(stream) => stream.slot_count(),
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
                } => SourceEvent::Output { slot, timestamp },
            }),
            Self::Hevc(stream) => stream.next_event().map(|event| match event {
                hevc::StreamEvent::Decode(picture) => {
                    SourceEvent::Decode(SourcePicture::Hevc(picture))
                }
                hevc::StreamEvent::Output {
                    slot, timestamp, ..
                } => SourceEvent::Output { slot, timestamp },
            }),
        }
    }
}

impl SourcePicture {
    /// The HDR10 metadata the stream gave (none for H.264).
    pub(crate) fn hdr(&self) -> HdrMetadata {
        match self {
            Self::H264(_) => HdrMetadata::default(),
            Self::Hevc(picture) => picture.hdr,
        }
    }

    /// The part of the picture its SPS shows.
    pub(crate) fn visible_rect(&self) -> VisibleRect {
        let rectangle = match self {
            Self::H264(picture) => picture.sps().visible_rectangle(),
            Self::Hevc(picture) => picture.sps().visible_rectangle(),
        };
        VisibleRect {
            left: rectangle.min.x,
            top: rectangle.min.y,
            width: rectangle.max.x - rectangle.min.x,
            height: rectangle.max.y - rectangle.min.y,
        }
    }
}
