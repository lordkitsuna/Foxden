//! P16.8d2: AV1 film grain added by the libplacebo stage, compared with
//! libdav1d's (the specification's grain synthesis) on a clip with
//! strong grain.

use foxden_gpu::Av1Decoder;
use foxden_gpu::Nv12Frame;
use foxden_gpu::PictureColour;
use foxden_gpu::PlaceboStage;
use foxden_gpu::ScaledFrame;
use foxden_gpu::SourcePicture;
use foxden_gpu::VideoColour;
use foxden_gpu::VisibleRect;
use foxden_gpu::av1::Av1Stream;
use foxden_gpu::av1::StreamEvent;

use crate::common;

/// `av1_heavy_grain`'s picture size.
const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;
const LUMA: usize = (WIDTH * HEIGHT) as usize;
const FRAME: usize = LUMA * 3 / 2;

/// `av1_heavy_grain`'s pictures rendered at their size, with their grain
/// or without.
fn render(with_grain: bool) -> Option<Vec<Nv12Frame>> {
    let device = common::video_device()?;
    let stage = PlaceboStage::new(&device).expect("libplacebo takes the device");
    let data = std::fs::read(common::fixture("av1_heavy_grain", "obu")).expect("fixture stream");
    let mut stream = Av1Stream::new();
    for unit in common::temporal_units(&data) {
        stream.push(0, unit).expect("the stream parses");
    }
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<Av1Decoder<'_>> = None;
    let mut target: Option<ScaledFrame<'_>> = None;
    let mut frames = Vec::new();
    let mut grained = 0;
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                let decoder = decoder.get_or_insert_with(|| {
                    Av1Decoder::new(&device, &picture, slot_count).expect("a decoder")
                });
                decoder.decode(&picture).expect("the frame decodes");
            }
            StreamEvent::Output {
                slot, film_grain, ..
            } => {
                let decoder = decoder.as_ref().expect("a frame was decoded first");
                let target =
                    target.get_or_insert_with(|| stage.new_frame(WIDTH, HEIGHT).expect("a target"));
                grained += usize::from(film_grain.is_some());
                let visible = VisibleRect {
                    left: 0,
                    top: 0,
                    width: WIDTH,
                    height: HEIGHT,
                };
                stage
                    .render(
                        &SourcePicture {
                            image: &decoder.output_image(slot).expect("the slot exists"),
                            visible,
                            colour: PictureColour::from(VideoColour::BT709),
                            film_grain: film_grain.as_deref().filter(|_| with_grain),
                        },
                        target,
                        VideoColour::BT709,
                        &[],
                    )
                    .expect("libplacebo renders");
                frames.push(target.read().expect("the rendered frame reads back"));
            }
        }
    }
    assert_eq!(grained, frames.len(), "every frame shown has grain");
    Some(frames)
}

/// Peak signal-to-noise ratio of two equally long sample planes, in dB.
fn psnr(actual: &[u8], expected: &[u8]) -> f64 {
    assert_eq!(actual.len(), expected.len(), "equal planes");
    let squared: f64 = actual
        .iter()
        .zip(expected)
        .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
        .sum();
    let mean = squared / f64::from(u32::try_from(actual.len()).expect("a small plane"));
    10.0 * (255.0_f64.powi(2) / mean.max(1e-10)).log10()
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

#[test]
fn av1_film_grain_is_added_as_libdav1d_adds_it() {
    let Some(grained) = render(true) else {
        return;
    };
    let plain = render(false).expect("the device opened before");
    let expected =
        std::fs::read(common::fixture("av1_heavy_grain", "grain.yuv")).expect("reference frames");
    assert_eq!(
        expected.len(),
        FRAME * grained.len(),
        "a reference per frame"
    );
    for (index, (with, without)) in grained.iter().zip(&plain).enumerate() {
        let reference = &expected[index * FRAME..(index + 1) * FRAME];
        let (luma, chroma) = reference.split_at(LUMA);
        // libplacebo's grain shaders follow the specification (luma is
        // ffmpeg's libplacebo filter's to 88 dB); its float rendering
        // rounds differently.
        let luma_with = psnr(&with.luma, luma);
        let luma_without = psnr(&without.luma, luma);
        assert!(
            luma_with > 40.0 && luma_with > luma_without + 6.0,
            "frame {index} luma: {luma_with:.1} dB with grain, {luma_without:.1} without"
        );
        // Chroma goes up to full size and back down through filters,
        // which smooth most of its grain away (ffmpeg's libplacebo filter
        // alike): the grain is there, and the picture stays as close as
        // that blur allows.
        let chroma_with = psnr(&with.chroma, &interleave(chroma));
        let change = psnr(&with.chroma, &without.chroma);
        assert!(
            chroma_with > 27.0 && change < 46.0,
            "frame {index} chroma: {chroma_with:.1} dB, {change:.1} dB from no grain"
        );
    }
}
