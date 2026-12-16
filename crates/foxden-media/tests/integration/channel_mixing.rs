//! P17.7a: `AudioMix` against jellyfin-ffmpeg: the harness signal in a
//! multichannel layout, as f32, through the downmix filters and `-ac`
//! Jellyfin asks for, compared bit for bit. Skipped without
//! jellyfin-ffmpeg.

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;

use foxden_audio::AudioSpec;
use foxden_audio::ChannelLayout;
use foxden_audio::PcmBuffer;
use foxden_audio::SampleType;
use foxden_media::audio_arguments::AudioEncodingSettings;
use foxden_media::audio_mix::AudioMix;
use foxden_media::down_mix_algorithm::DownMixAlgorithm;

use crate::pgs_script;

/// One mix: the decoded layout, the name Jellyfin stores, the channels
/// asked for and the settings.
struct Case {
    layout: &'static str,
    stored: &'static str,
    channels: u16,
    down_mix: DownMixAlgorithm,
    boost: f64,
}

impl Case {
    fn settings(&self) -> AudioEncodingSettings {
        AudioEncodingSettings {
            down_mix: self.down_mix,
            down_mix_boost: self.boost,
            enable_audio_vbr: false,
        }
    }
}

/// What jellyfin-ffmpeg makes of `input` (f32 in `layout`) with the
/// filters and `-ac` of `case`.
fn ffmpeg_mix(ffmpeg: &Path, case: &Case, input: &PcmBuffer) -> Vec<f32> {
    let settings = case.settings();
    let layout = ChannelLayout::from_name(case.layout).expect("named");
    let mut filters = Vec::new();
    if case.channels == 2 && layout.channel_count() > 2 {
        if let Some(filter) = settings.down_mix.filter(case.stored) {
            filters.push(filter);
        }
        #[expect(clippy::float_cmp, reason = "as the arguments compare it")]
        if case.boost != 1.0 {
            filters.push(format!("volume={}", case.boost));
        }
    }
    let rate = input.spec().sample_rate.to_string();
    let channels = case.channels.to_string();
    let mut arguments = vec![
        "-v",
        "error",
        "-f",
        "f32le",
        "-ar",
        &rate,
        "-ch_layout",
        case.layout,
        "-i",
        "-",
    ];
    let joined = filters.join(",");
    if !joined.is_empty() {
        arguments.extend(["-af", &joined]);
    }
    arguments.extend(["-ac", &channels, "-f", "f32le", "-"]);
    let mut child = Command::new(ffmpeg)
        .args(&arguments)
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
    let output = child.wait_with_output().expect("ffmpeg runs");
    writer.join().expect("writer").expect("written");
    assert!(
        output.status.success(),
        "ffmpeg {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let spec = AudioSpec::new(input.spec().sample_rate, case.channels);
    PcmBuffer::from_f32le_bytes(spec, &output.stdout)
        .samples()
        .to_vec()
}

fn check(ffmpeg: &Path, case: &Case) -> Option<String> {
    let layout = ChannelLayout::from_name(case.layout).expect("named");
    let spec = AudioSpec::new(48_000, layout.channel_count());
    let input = foxden_audio::test_signal(spec, 48_000);
    let mix = AudioMix {
        input: layout,
        stored_layout: case.stored.to_owned(),
        output_channels: Some(case.channels),
    };
    let settings = case.settings();
    let ours = mix
        .mixer(&settings, SampleType::Float)
        .expect("the mix is native")
        .mix(&input);
    let theirs = ffmpeg_mix(ffmpeg, case, &input);
    let name = format!(
        "{} ({}) to {} with {:?} x{}",
        case.layout, case.stored, case.channels, case.down_mix, case.boost
    );
    if ours.samples().len() != theirs.len() {
        return Some(format!(
            "{name}: {} samples, ffmpeg {}",
            ours.samples().len(),
            theirs.len()
        ));
    }
    let differing = ours
        .samples()
        .iter()
        .zip(&theirs)
        .filter(|(ours, theirs)| ours.to_bits() != theirs.to_bits())
        .count();
    (differing > 0).then(|| format!("{name}: {differing} samples differ"))
}

#[test]
fn downmixes_and_rematrices_match_ffmpeg_bit_for_bit() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let mut cases = Vec::new();
    let algorithms = [
        DownMixAlgorithm::Dave750,
        DownMixAlgorithm::NightmodeDialogue,
        DownMixAlgorithm::Rfc7845,
        DownMixAlgorithm::Ac4,
        DownMixAlgorithm::None,
    ];
    let layouts = [
        ("5.1", "5.1"),
        ("5.1(side)", "5.1"),
        ("7.1", "7.1"),
        ("5.0", "5.0"),
        ("5.0(side)", "5.0"),
        ("3.0", "3.0"),
        ("quad", "quad"),
        ("6.1", "6.1"),
        ("7.0", "7.0"),
        ("2.1", "2.1"),
        ("4.0", "4.0"),
    ];
    for down_mix in algorithms {
        for (layout, stored) in layouts {
            for boost in [1.0, 2.0] {
                cases.push(Case {
                    layout,
                    stored,
                    channels: 2,
                    down_mix,
                    boost,
                });
            }
        }
    }
    for (layout, channels) in [
        ("mono", 2),
        ("stereo", 1),
        ("5.1(side)", 6),
        ("7.1", 6),
        ("5.1", 1),
    ] {
        cases.push(Case {
            layout,
            stored: layout,
            channels,
            down_mix: DownMixAlgorithm::Dave750,
            boost: 2.0,
        });
    }
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| check(&ffmpeg, case))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
