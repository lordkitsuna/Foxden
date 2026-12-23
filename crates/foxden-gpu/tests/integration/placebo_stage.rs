//! P16.4: decoded pictures through the libplacebo stage, compared with
//! the decoder's own output (and CPU references) within the error
//! libplacebo's dithering and filtering leave; P16.7: HDR tone mapped as
//! jellyfin-ffmpeg's libplacebo filter does it.

use foxden_gpu::ColourPrimaries;
use foxden_gpu::DecodedFrame;
use foxden_gpu::H264Decoder;
use foxden_gpu::HdrMetadata;
use foxden_gpu::HevcDecoder;
use foxden_gpu::MatrixCoefficients;
use foxden_gpu::Nv12Frame;
use foxden_gpu::Overlay;
use foxden_gpu::OverlayImage;
use foxden_gpu::P010Frame;
use foxden_gpu::PictureColour;
use foxden_gpu::PlaceboStage;
use foxden_gpu::ScaledFrame;
use foxden_gpu::SourcePicture;
use foxden_gpu::ToneMapAlgorithm;
use foxden_gpu::TransferCharacteristics;
use foxden_gpu::VideoColour;
use foxden_gpu::VisibleRect;
use foxden_gpu::h264::H264Stream;
use foxden_gpu::h264::StreamEvent;
use foxden_gpu::hevc::HevcStream;
use foxden_gpu::hevc::StreamEvent as HevcEvent;

use crate::common;

/// How the stage renders each picture: the target size (from the
/// visible rectangle) and the colours on both sides.
struct Rendering {
    size: fn(VisibleRect) -> (u32, u32),
    colour: VideoColour,
    target_colour: VideoColour,
    overlays: Vec<TestOverlay>,
}

/// An overlay image and where it goes, in target pixels.
struct TestOverlay {
    image_width: u32,
    image_height: u32,
    rgba: Vec<u8>,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

fn upload<'stage>(
    stage: &'stage PlaceboStage<'_>,
    overlays: &[TestOverlay],
) -> Vec<OverlayImage<'stage>> {
    let mut images = Vec::new();
    for overlay in overlays {
        let image = stage
            .upload_overlay(overlay.image_width, overlay.image_height, &overlay.rgba)
            .expect("the overlay uploads");
        images.push(image);
    }
    images
}

fn place<'image>(
    overlays: &[TestOverlay],
    images: &'image [OverlayImage<'image>],
) -> Vec<Overlay<'image>> {
    let mut placed = Vec::new();
    for (overlay, image) in overlays.iter().zip(images) {
        placed.push(Overlay {
            image,
            left: as_float(overlay.left),
            top: as_float(overlay.top),
            width: as_float(overlay.width),
            height: as_float(overlay.height),
        });
    }
    placed
}

/// Decodes `name`, renders each output picture as `rendering` says and
/// calls `check` with the picture as decoded and as rendered.
fn check_renders(name: &str, rendering: &Rendering, mut check: impl FnMut(&Nv12Frame, &Nv12Frame)) {
    let Some(device) = common::video_device() else {
        return;
    };
    let stage = PlaceboStage::new(&device).expect("libplacebo takes the device");
    let errors = PlaceboStage::logged_errors();
    let images = upload(&stage, &rendering.overlays);
    let overlays = place(&rendering.overlays, &images);
    let data = std::fs::read(common::fixture(name, "h264")).expect("fixture stream");
    let mut stream = H264Stream::new();
    stream.push(0, &data).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<H264Decoder<'_>> = None;
    let mut target: Option<ScaledFrame<'_>> = None;
    let mut visible = None;
    let mut outputs = 0;
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                if decoder.is_none() {
                    decoder =
                        Some(H264Decoder::new(&device, &picture, slot_count).expect("a decoder"));
                }
                visible = Some(common::visible_rect(&picture));
                let decoder = decoder.as_mut().expect("made above");
                decoder.decode(&picture).expect("the picture decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a picture was decoded first");
                let visible = visible.expect("a picture was decoded first");
                let decoded = decoder.read_output(slot).expect("the frame reads back");
                if target.is_none() {
                    let (width, height) = (rendering.size)(visible);
                    target = Some(stage.new_frame(width, height).expect("a target"));
                }
                let target = target.as_mut().expect("made above");
                stage
                    .render(
                        &SourcePicture::new(
                            &decoder.output_image(slot).expect("the slot exists"),
                            visible,
                            PictureColour::from(rendering.colour),
                        ),
                        target,
                        rendering.target_colour,
                        &overlays,
                    )
                    .expect("libplacebo renders");
                let rendered = target.read().expect("the rendered frame reads back");
                check(&decoded, &rendered);
                outputs += 1;
            }
        }
    }
    assert!(outputs > 0, "{name}: pictures came out");
    assert_eq!(
        PlaceboStage::logged_errors(),
        errors,
        "{name}: libplacebo logged no error"
    );
}

fn as_float(value: u32) -> f32 {
    f32::from(u16::try_from(value).expect("a small coordinate"))
}

/// Peak signal-to-noise ratio of two equally long sample planes, in dB.
fn psnr(actual: &[u8], expected: &[u8]) -> f64 {
    assert_eq!(actual.len(), expected.len(), "plane sizes");
    let mut squared = 0.0;
    for (a, b) in actual.iter().zip(expected) {
        let difference = f64::from(*a) - f64::from(*b);
        squared += difference * difference;
    }
    let mean = squared / f64::from(u32::try_from(actual.len()).expect("a small plane"));
    if mean == 0.0 {
        return f64::INFINITY;
    }
    10.0 * (255.0 * 255.0 / mean).log10()
}

fn max_difference(actual: &[u8], expected: &[u8]) -> u8 {
    let mut largest = 0;
    for (a, b) in actual.iter().zip(expected) {
        largest = largest.max(a.abs_diff(*b));
    }
    largest
}

#[test]
fn same_size_and_colour_keeps_the_picture() {
    let rendering = Rendering {
        size: |visible| (visible.width, visible.height),
        colour: VideoColour::BT709,
        target_colour: VideoColour::BT709,
        overlays: Vec::new(),
    };
    check_renders("h264_baseline", &rendering, |frame, actual| {
        // Only dithering moves luma. Chroma goes up to full size and back
        // down through filters, which blur testsrc2's sharp colour edges
        // (whatever the chroma siting: measured 31 dB).
        assert!(
            max_difference(&actual.luma, &frame.luma) <= 1,
            "luma within 1"
        );
        let chroma_psnr = psnr(&actual.chroma, &frame.chroma);
        assert!(chroma_psnr > 28.0, "chroma PSNR {chroma_psnr:.1} dB");
    });
}

#[test]
fn compiled_shaders_are_kept_for_the_next_stage() {
    if common::video_device().is_none() {
        return;
    }
    let rendering = Rendering {
        size: |visible| (visible.width / 2, visible.height / 2),
        colour: VideoColour::BT709,
        target_colour: VideoColour::BT709,
        overlays: Vec::new(),
    };
    check_renders("h264_baseline", &rendering, |_, _| {});
    assert!(
        PlaceboStage::cached_shaders() > 0,
        "the render's shaders are in the process's cache"
    );
}

/// Whether (`x`, `y`) lies in `rect` (left, top, width, height) grown by
/// `grow` pixels on each side (shrunk when negative).
fn in_rect(x: usize, y: usize, rect: [usize; 4], grow: isize) -> bool {
    let [left, top, width, height] = rect.map(|value| isize::try_from(value).expect("small"));
    let x = isize::try_from(x).expect("small");
    let y = isize::try_from(y).expect("small");
    x >= left - grow && x < left + width + grow && y >= top - grow && y < top + height + grow
}

/// Draws an opaque `colour` over (8, 8) 32x16 and white at half alpha,
/// a 2x2 image stretched over (48, 24) 40x32 (the picture is 96x64), on
/// pictures rendered from and to `video` colours; the opaque overlay
/// must come out as `expected` (Y, Cb, Cr) within 1.
fn check_overlays(video: VideoColour, colour: [u8; 4], expected: [u8; 3]) {
    let red_rect = [8, 8, 32, 16];
    let white_rect = [48, 24, 40, 32];
    let overlay = |rect: [usize; 4], side: u32, rgba: [u8; 4]| {
        let [left, top, width, height] = rect.map(|value| u32::try_from(value).expect("small"));
        TestOverlay {
            image_width: side,
            image_height: side,
            rgba: rgba.repeat(usize::try_from(side * side).expect("small")),
            left,
            top,
            width,
            height,
        }
    };
    let rendering = Rendering {
        size: |visible| (visible.width, visible.height),
        colour: video,
        target_colour: video,
        overlays: vec![
            overlay(red_rect, 4, colour),
            overlay(white_rect, 2, [255, 255, 255, 128]),
        ],
    };
    check_renders("h264_baseline", &rendering, |frame, actual| {
        let width = usize::try_from(actual.width).expect("small");
        let alpha = 128.0 / 255.0;
        for (index, sample) in actual.luma.iter().enumerate() {
            let (x, y) = (index % width, index / width);
            let under = frame.luma[index];
            if in_rect(x, y, red_rect, -1) {
                assert!(
                    sample.abs_diff(expected[0]) <= 1,
                    "overlay luma {sample} at {x}, {y}"
                );
            } else if in_rect(x, y, white_rect, -1) {
                // White (235) at 128/255 over the picture.
                let expected = 235.0 * alpha + f64::from(under) * (1.0 - alpha);
                assert!(
                    (f64::from(*sample) - expected).abs() <= 2.0,
                    "blended luma {sample} at {x}, {y}, expected {expected:.1}"
                );
            } else if !in_rect(x, y, red_rect, 2) && !in_rect(x, y, white_rect, 2) {
                assert!(
                    sample.abs_diff(under) <= 1,
                    "luma {sample} at {x}, {y} moved"
                );
            }
        }
        // The overlay's chroma inside its chroma rectangle.
        let [left, top, red_width, red_height] = red_rect.map(|value| value / 2);
        for row in top + 1..top + red_height - 1 {
            for column in left + 1..left + red_width - 1 {
                let at = (row * width / 2 + column) * 2;
                let (cb, cr) = (actual.chroma[at], actual.chroma[at + 1]);
                assert!(
                    cb.abs_diff(expected[1]) <= 1 && cr.abs_diff(expected[2]) <= 1,
                    "overlay chroma {cb}, {cr} at {column}, {row}"
                );
            }
        }
    });
}

#[test]
fn overlays_are_drawn_in_the_target_colours() {
    // Red in BT.709 limited range.
    check_overlays(VideoColour::BT709, [255, 0, 0, 255], [63, 102, 240]);
}

#[test]
fn overlays_on_unspecified_colours_take_the_guessed_matrix() {
    // libplacebo guesses BT.601 for this standard definition picture, as
    // ffmpeg's overlay converts for unspecified video: orange as BT.601.
    let unspecified = VideoColour {
        primaries: ColourPrimaries(2),
        transfer: TransferCharacteristics(2),
        matrix: MatrixCoefficients(2),
        full_range: false,
    };
    check_overlays(unspecified, [242, 199, 13, 255], [180, 40, 160]);
}

/// A 2x2 box average of a plane of `width` columns of `components`
/// interleaved samples.
fn halve(plane: &[u8], width: usize, components: usize) -> Vec<u8> {
    let row = width * components;
    let height = plane.len() / row;
    let mut half = Vec::with_capacity(plane.len() / 4);
    for y in (0..height).step_by(2) {
        for x in (0..width).step_by(2) {
            for component in 0..components {
                let at = |dx: usize, dy: usize| {
                    u32::from(plane[(y + dy) * row + (x + dx) * components + component])
                };
                let sum = at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1);
                half.push(u8::try_from((sum + 2) / 4).expect("an average of bytes"));
            }
        }
    }
    half
}

#[test]
fn halving_matches_a_box_filter() {
    let rendering = Rendering {
        size: |visible| (visible.width / 2, visible.height / 2),
        colour: VideoColour::BT709,
        target_colour: VideoColour::BT709,
        overlays: Vec::new(),
    };
    check_renders("h264_baseline", &rendering, |frame, actual| {
        let width = usize::try_from(frame.width).expect("a small width");
        let luma = halve(&frame.luma, width, 1);
        let chroma = halve(&frame.chroma, width / 2, 2);
        // libplacebo's kernel is sharper than a box, which testsrc2's
        // edges show (measured 27 dB); a shifted or misscaled picture
        // matches far worse (19 dB).
        // The box average one luma sample to the left: what a misplaced
        // picture would match.
        let half_width = width / 2;
        let mut shifted = luma.clone();
        for (index, value) in shifted.iter_mut().enumerate() {
            if index % half_width + 1 < half_width {
                *value = luma[index + 1];
            }
        }
        let luma_psnr = psnr(&actual.luma, &luma);
        let chroma_psnr = psnr(&actual.chroma, &chroma);
        let shifted_psnr = psnr(&actual.luma, &shifted);
        assert!(luma_psnr > 25.0, "luma PSNR {luma_psnr:.1} dB");
        assert!(
            luma_psnr > shifted_psnr + 5.0,
            "box ({luma_psnr:.1} dB) beats shifted ({shifted_psnr:.1} dB)"
        );
        assert!(chroma_psnr > 25.0, "chroma PSNR {chroma_psnr:.1} dB");
    });
}

/// Limited-range Y'CbCr to R'G'B' (0-1) and back with matrix
/// coefficients `kr`, `kb`.
fn to_rgb(y: u8, cb: u8, cr: u8, kr: f64, kb: f64) -> [f64; 3] {
    let y = (f64::from(y) - 16.0) / 219.0;
    let pb = (f64::from(cb) - 128.0) / 224.0;
    let pr = (f64::from(cr) - 128.0) / 224.0;
    let kg = 1.0 - kr - kb;
    let r = y + 2.0 * (1.0 - kr) * pr;
    let b = y + 2.0 * (1.0 - kb) * pb;
    let g = (y - kr * r - kb * b) / kg;
    [r, g, b]
}

fn to_luma(rgb: [f64; 3], kr: f64, kb: f64) -> u8 {
    let [r, g, b] = rgb;
    let y = kr * r + (1.0 - kr - kb) * g + kb * b;
    let value = (16.0 + 219.0 * y).round().clamp(0.0, 255.0);
    // In range after the clamp.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let value = value as u8;
    value
}

#[test]
fn bt601_converts_to_bt709() {
    let rendering = Rendering {
        size: |visible| (visible.width, visible.height),
        colour: VideoColour {
            matrix: MatrixCoefficients(6),
            ..VideoColour::BT709
        },
        target_colour: VideoColour::BT709,
        overlays: Vec::new(),
    };
    check_renders("h264_baseline", &rendering, |frame, actual| {
        let width = usize::try_from(frame.width).expect("a small width");
        let mut expected = Vec::with_capacity(frame.luma.len());
        for (index, luma) in frame.luma.iter().enumerate() {
            let (x, y) = (index % width, index / width);
            let chroma = (y / 2) * width + (x / 2) * 2;
            let rgb = to_rgb(
                *luma,
                frame.chroma[chroma],
                frame.chroma[chroma + 1],
                0.299,
                0.114,
            );
            expected.push(to_luma(rgb, 0.2126, 0.0722));
        }
        let unconverted = psnr(&frame.luma, &expected);
        let converted = psnr(&actual.luma, &expected);
        // Chroma upsampling differs from the nearest sample used here.
        assert!(converted > 30.0, "luma PSNR {converted:.1} dB");
        assert!(
            converted > unconverted + 3.0,
            "converted ({converted:.1} dB) beats unconverted ({unconverted:.1} dB)"
        );
    });
}

/// A 10-bit P010 plane as 8-bit samples, rounded.
fn to_8_bit(plane: &[u16]) -> Vec<u8> {
    plane
        .iter()
        .map(|sample| u8::try_from(((sample >> 6) + 2) >> 2).unwrap_or(u8::MAX))
        .collect()
}

/// Compares a 10-bit picture with its 8-bit rendering.
fn check_ten_bit(decoded: &P010Frame, rendered: &Nv12Frame) {
    // Dithering moves luma by one at most, and samples below
    // black or above white are clipped (through RGB); chroma
    // is blurred as in `same_size_and_colour_keeps_the_picture`.
    let luma: Vec<u8> = to_8_bit(&decoded.luma)
        .into_iter()
        .map(|sample| sample.clamp(16, 235))
        .collect();
    let difference = max_difference(&rendered.luma, &luma);
    assert!(
        difference <= 1,
        "luma differs by {difference} from the 10-bit picture, expected at most 1"
    );
    let chroma_psnr = psnr(&rendered.chroma, &to_8_bit(&decoded.chroma));
    assert!(chroma_psnr > 28.0, "chroma PSNR {chroma_psnr:.1} dB");
}

#[test]
fn ten_bit_pictures_render_to_8_bits() {
    let Some(device) = common::video_device() else {
        return;
    };
    let stage = PlaceboStage::new(&device).expect("libplacebo takes the device");
    let data = std::fs::read(common::fixture("hevc_main10", "hevc")).expect("fixture stream");
    let mut stream = HevcStream::new();
    stream.push(0, &data).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<HevcDecoder<'_>> = None;
    let mut target: Option<ScaledFrame<'_>> = None;
    let mut outputs = 0;
    while let Some(event) = stream.next_event() {
        match event {
            HevcEvent::Decode(picture) => {
                let decoder = decoder.get_or_insert_with(|| {
                    HevcDecoder::new(&device, &picture, slot_count).expect("a decoder")
                });
                decoder.decode(&picture).expect("the picture decodes");
            }
            HevcEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a picture was decoded first");
                let Ok(DecodedFrame::P010(decoded)) = decoder.read_output(slot) else {
                    panic!("a 10-bit picture reads back as P010");
                };
                let visible = VisibleRect {
                    left: 0,
                    top: 0,
                    width: decoded.width,
                    height: decoded.height,
                };
                let target = target.get_or_insert_with(|| {
                    stage
                        .new_frame(decoded.width, decoded.height)
                        .expect("a target")
                });
                stage
                    .render(
                        &SourcePicture::new(
                            &decoder.output_image(slot).expect("the slot exists"),
                            visible,
                            PictureColour::from(VideoColour::BT709),
                        ),
                        target,
                        VideoColour::BT709,
                        &[],
                    )
                    .expect("libplacebo renders");
                let rendered = target.read().expect("the rendered frame reads back");
                check_ten_bit(&decoded, &rendered);
                outputs += 1;
            }
        }
    }
    assert!(outputs > 0, "pictures came out");
}

/// `hevc_hdr10`'s colours: PQ in BT.2020, limited range.
const HDR10: VideoColour = VideoColour {
    primaries: ColourPrimaries(9),
    transfer: TransferCharacteristics(16),
    matrix: MatrixCoefficients(9),
    full_range: false,
};

/// `hevc_hdr10`'s picture size.
const HDR10_WIDTH: u32 = 96;
const HDR10_HEIGHT: u32 = 64;
/// The size of one `hevc_hdr10` picture's luma plane, and of the whole
/// picture in yuv420p or NV12.
const HDR10_LUMA: usize = (HDR10_WIDTH * HDR10_HEIGHT) as usize;
const HDR10_FRAME: usize = HDR10_LUMA * 3 / 2;

/// Which HDR metadata the source picture is described with.
#[derive(Clone, Copy)]
enum Metadata {
    FromStream,
    None,
}

/// `hevc_hdr10` tone mapped to BT.709: its first four pictures, and the
/// HDR metadata the stream gave.
struct ToneMapped {
    frames: Vec<Nv12Frame>,
    hdr: HdrMetadata,
}

/// Decodes `hevc_hdr10` and renders its first four pictures to BT.709
/// with `algorithm`, described with `metadata`.
fn tone_map_hdr10(algorithm: ToneMapAlgorithm, metadata: Metadata) -> Option<ToneMapped> {
    let device = common::video_device()?;
    let stage = PlaceboStage::new(&device).expect("libplacebo takes the device");
    stage.set_tone_mapping(algorithm);
    let data = std::fs::read(common::fixture("hevc_hdr10", "hevc")).expect("fixture stream");
    let mut stream = HevcStream::new();
    stream.push(0, &data).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<HevcDecoder<'_>> = None;
    let mut target: Option<ScaledFrame<'_>> = None;
    let mut hdr = HdrMetadata::default();
    let mut frames = Vec::new();
    while let Some(event) = stream.next_event() {
        match event {
            HevcEvent::Decode(picture) => {
                let decoder = decoder.get_or_insert_with(|| {
                    HevcDecoder::new(&device, &picture, slot_count).expect("a decoder")
                });
                decoder.decode(&picture).expect("the picture decodes");
                hdr = picture.hdr;
            }
            HevcEvent::Output { slot, .. } if frames.len() < 4 => {
                let decoder = decoder.as_ref().expect("a picture was decoded first");
                let target = target.get_or_insert_with(|| {
                    stage
                        .new_frame(HDR10_WIDTH, HDR10_HEIGHT)
                        .expect("a target")
                });
                let visible = VisibleRect {
                    left: 0,
                    top: 0,
                    width: HDR10_WIDTH,
                    height: HDR10_HEIGHT,
                };
                let colour = PictureColour {
                    description: HDR10,
                    hdr: match metadata {
                        Metadata::FromStream => hdr,
                        Metadata::None => HdrMetadata::default(),
                    },
                };
                let image = decoder.output_image(slot).expect("the slot exists");
                let picture = SourcePicture::new(&image, visible, colour);
                stage
                    .render(&picture, target, VideoColour::BT709, &[])
                    .expect("libplacebo renders");
                frames.push(target.read().expect("the rendered frame reads back"));
            }
            HevcEvent::Output { .. } => {}
        }
    }
    assert_eq!(frames.len(), 4, "four pictures came out");
    Some(ToneMapped { frames, hdr })
}

#[test]
fn hdr10_metadata_and_algorithm_shape_the_tone_mapping() {
    let Some(mapped) = tone_map_hdr10(ToneMapAlgorithm::Bt2390, Metadata::FromStream) else {
        return;
    };
    let display = mapped
        .hdr
        .mastering_display
        .expect("the mastering display message");
    assert_eq!(display.max_luminance, 10_000_000, "1000 cd/m² mastering");
    let light = mapped.hdr.content_light.expect("the content light message");
    assert_eq!(light.max_content, 1000, "MaxCLL");

    let clipped = tone_map_hdr10(ToneMapAlgorithm::Clip, Metadata::FromStream)
        .expect("the device is still there");
    let unmastered = tone_map_hdr10(ToneMapAlgorithm::Bt2390, Metadata::None)
        .expect("the device is still there");
    for (index, frame) in mapped.frames.iter().enumerate() {
        let against_clip = psnr(&frame.luma, &clipped.frames[index].luma);
        assert!(
            against_clip < 30.0,
            "frame {index}: BT.2390 and clipping agree ({against_clip:.1} dB)"
        );
        let against_unmastered = psnr(&frame.luma, &unmastered.frames[index].luma);
        assert!(
            against_unmastered < 30.0,
            "frame {index}: the metadata changes nothing ({against_unmastered:.1} dB)"
        );
    }
}

#[test]
fn hdr10_is_tone_mapped_as_ffmpeg_does_with_the_same_libplacebo() {
    let version = PlaceboStage::LIBRARY_API_VERSION;
    let reference = common::fixture("hevc_hdr10", &format!("placebo{version}.yuv"));
    let Ok(expected) = std::fs::read(&reference) else {
        // How libplacebo tone maps changes between versions (ADR 0050).
        eprintln!(
            "no hevc_hdr10 reference for libplacebo API {version}: \
             scripts/gen-video-fixtures.sh makes one with an ffmpeg linked to it"
        );
        return;
    };
    let Some(mapped) = tone_map_hdr10(ToneMapAlgorithm::Bt2390, Metadata::FromStream) else {
        return;
    };
    assert_eq!(expected.len(), HDR10_FRAME * 4, "four reference frames");
    for (index, frame) in mapped.frames.iter().enumerate() {
        let reference = &expected[index * HDR10_FRAME..(index + 1) * HDR10_FRAME];
        let (luma, chroma) = reference.split_at(HDR10_LUMA);
        // The same shaders; dithering differs.
        let luma_psnr = psnr(&frame.luma, luma);
        assert!(
            luma_psnr > 37.0,
            "frame {index}: luma PSNR {luma_psnr:.1} dB"
        );
        let chroma_psnr = psnr(&frame.chroma, &interleave(chroma));
        assert!(
            chroma_psnr > 39.0,
            "frame {index}: chroma PSNR {chroma_psnr:.1} dB"
        );
    }
}

/// Planar Cb then Cr (yuv420p) as interleaved CbCr (NV12).
fn interleave(planes: &[u8]) -> Vec<u8> {
    let (cb, cr) = planes.split_at(planes.len() / 2);
    let mut chroma = Vec::with_capacity(planes.len());
    for (b, r) in cb.iter().zip(cr) {
        chroma.extend([*b, *r]);
    }
    chroma
}
