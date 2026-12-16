//! P17.7b: foxden-audio's `Resampler` against jellyfin-ffmpeg's `-ar`: the
//! harness signal as f32 at the rates clients and sources use, fed in
//! uneven chunks, compared sample by sample: bit for bit with
//! swresample's C code (`-cpuflags 0`), and within rounding with its
//! default SIMD code, which sums in another order. Skipped without
//! jellyfin-ffmpeg.

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;

use foxden_audio::AudioSpec;
use foxden_audio::PcmBuffer;
use foxden_audio::Resampler;

use crate::pgs_script;

/// The largest difference allowed, about -120 dBFS: rounding only.
const TOLERANCE: f32 = 1e-6;

/// Which of swresample's code paths jellyfin-ffmpeg runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Code {
    C,
    Simd,
}

/// What jellyfin-ffmpeg makes of `input` at `output_rate`.
fn ffmpeg_resample(ffmpeg: &Path, input: &PcmBuffer, output_rate: u32, code: Code) -> Vec<f32> {
    let spec = input.spec();
    let rate = spec.sample_rate.to_string();
    let channels = spec.channels.to_string();
    let output = output_rate.to_string();
    let cpu_flags = match code {
        Code::C => "0",
        Code::Simd => "-0",
    };
    let arguments = [
        "-cpuflags",
        cpu_flags,
        "-v",
        "error",
        "-f",
        "f32le",
        "-ar",
        &rate,
        "-ac",
        &channels,
        "-i",
        "-",
        "-ar",
        &output,
        "-f",
        "f32le",
        "-",
    ];
    let mut child = Command::new(ffmpeg)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run ffmpeg");
    let mut bytes = Vec::with_capacity(input.samples().len() * 4);
    for sample in input.samples() {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    let mut stdin = child.stdin.take().expect("stdin");
    let writer = std::thread::spawn(move || stdin.write_all(&bytes));
    let result = child.wait_with_output().expect("ffmpeg runs");
    writer.join().expect("writer").expect("written");
    assert!(
        result.status.success(),
        "ffmpeg {arguments:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    PcmBuffer::from_f32le_bytes(AudioSpec::new(output_rate, spec.channels), &result.stdout)
        .samples()
        .to_vec()
}

/// Ours, fed in chunks of growing, uneven sizes.
fn native_resample(input: &PcmBuffer, output_rate: u32) -> Vec<f32> {
    let spec = input.spec();
    let channels = usize::from(spec.channels);
    let mut resampler =
        Resampler::try_new(spec.channels, spec.sample_rate, output_rate).expect("a ratio");
    let mut samples = Vec::new();
    let mut start = 0;
    let mut chunk = 1;
    while start < input.frame_count() {
        let end = (start + chunk).min(input.frame_count());
        let part = input.samples()[start * channels..end * channels].to_vec();
        let pcm = PcmBuffer::from_interleaved(spec, part);
        samples.extend_from_slice(resampler.process(&pcm).samples());
        start = end;
        chunk = chunk * 3 + 7;
    }
    samples.extend_from_slice(resampler.finish().samples());
    samples
}

#[test]
fn rates_convert_as_ffmpeg_converts_them() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let conversions: [(u32, u32, usize); 11] = [
        (44_100, 48_000, 2),
        (48_000, 44_100, 2),
        (96_000, 48_000, 2),
        (48_000, 96_000, 1),
        (22_050, 48_000, 2),
        (8_000, 48_000, 1),
        (32_000, 48_000, 6),
        (48_000, 16_000, 2),
        (88_200, 48_000, 2),
        (192_000, 44_100, 2),
        (44_100, 32_000, 2),
    ];
    let mut failures = Vec::new();
    for (input_rate, output_rate, channels) in conversions {
        let channels = u16::try_from(channels).expect("small");
        for frames in [20, 30, 33, 1000, 48_000] {
            let input = foxden_audio::test_signal(AudioSpec::new(input_rate, channels), frames);
            let actual = native_resample(&input, output_rate);
            for code in [Code::C, Code::Simd] {
                let expected = ffmpeg_resample(&ffmpeg, &input, output_rate, code);
                let mut largest: f32 = 0.0;
                for (ours, theirs) in actual.iter().zip(&expected) {
                    largest = largest.max((ours - theirs).abs());
                }
                let allowed = match code {
                    Code::C => 0.0,
                    Code::Simd => TOLERANCE,
                };
                if actual.len() != expected.len() || largest > allowed {
                    failures.push(format!(
                        "{input_rate}->{output_rate} x{channels}, {frames} frames, {code:?}: {} samples (ffmpeg {}), largest difference {largest:e}",
                        actual.len(),
                        expected.len()
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
