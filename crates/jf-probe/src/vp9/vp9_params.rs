//! `video_params`: a VP9 stream's codec fields. Nothing is known before
//! decoding, so ffmpeg decodes the first frame, whose header sets the
//! profile, size, pixel format, range and matrix; primaries and transfer
//! stay the container's.

use crate::video_params::Colour;
use crate::video_params::VideoParams;
use crate::vp9::frame_header::FrameHeader;

/// `AVCOL_SPC_UNSPECIFIED`.
const UNSPECIFIED: u32 = 2;

/// The fields for a stream whose first packet is `first_sample`, in a
/// container that declares `container` colour.
#[must_use]
pub fn video_params(first_sample: &[u8], container: Colour) -> Option<VideoParams> {
    let header = FrameHeader::parse_packet(first_sample)?;
    Some(VideoParams {
        profile: Some(format!("Profile {}", header.profile)),
        pix_fmt: Some(pixel_format(&header)),
        refs: Some(1),
        colour: Colour {
            range: Some(if header.full_range { 2 } else { 1 }),
            matrix: Some(header.colour_space).filter(|space| *space != UNSPECIFIED),
            ..container
        },
        size: Some((header.width, header.height)),
        ..VideoParams::default()
    })
}

fn pixel_format(header: &FrameHeader) -> String {
    let base = match header.subsampling {
        _ if header.colour_space == 0 => "gbrp",
        (true, true) => "yuv420p",
        (true, false) => "yuv422p",
        (false, true) => "yuv440p",
        (false, false) => "yuv444p",
    };
    match header.bit_depth {
        8 => base.to_owned(),
        depth => format!("{base}{depth}le"),
    }
}
