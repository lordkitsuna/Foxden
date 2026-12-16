//! `docs/codec-status.md` (ADR 0040): every decoder and encoder case of
//! the conformance harness, and a summary per codec family with what is
//! enabled. `cargo xtask codec-status` runs this with
//! `UPDATE_CODEC_STATUS=1` to write the file; otherwise the test checks
//! it is current. Skipped without jellyfin-ffmpeg, which the cases need.

use std::fmt::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_audio::AudioCodec;
use foxden_audio::AudioSpec;
use foxden_audio::CodecDirection;
use foxden_audio::PcmEncoding;
use foxden_audio::SignalComparison;
use foxden_audio::TestSignal;
use foxden_media::conformance_case::CaseOutcome;
use foxden_media::conformance_case::ConformanceCase;
use foxden_media::encoder_case::EncoderCase;
use foxden_media::encoder_case::EncoderOutcome;
use foxden_media::encoder_case::RoundTrip;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

/// The encoder configurations the harness checks; lossy ones on both
/// signals.
fn encoder_cases() -> Vec<EncoderCase> {
    let case = |codec, channels, bit_rate| EncoderCase {
        codec,
        spec: AudioSpec::new(48_000, channels),
        bit_rate,
        seconds: 3,
        signal: TestSignal::Tones,
    };
    let transients = |codec, channels, bit_rate| EncoderCase {
        signal: TestSignal::Transients,
        ..case(codec, channels, Some(bit_rate))
    };
    vec![
        case(AudioCodec::Pcm(PcmEncoding::S16Le), 2, None),
        case(AudioCodec::Pcm(PcmEncoding::S24Le), 6, None),
        case(AudioCodec::Pcm(PcmEncoding::F32Le), 1, None),
        case(AudioCodec::Flac, 2, None),
        case(AudioCodec::Flac, 6, None),
        case(AudioCodec::Opus, 2, Some(128_000)),
        case(AudioCodec::Opus, 6, Some(256_000)),
        transients(AudioCodec::Opus, 2, 128_000),
        case(AudioCodec::Aac, 2, Some(128_000)),
        case(AudioCodec::Aac, 2, Some(96_000)),
        case(AudioCodec::Aac, 6, Some(384_000)),
        transients(AudioCodec::Aac, 2, 128_000),
        transients(AudioCodec::Aac, 6, 384_000),
    ]
}

/// How one case went, for the tables and the summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Passes,
    Fails,
    Unsupported,
}

fn snr(comparison: &SignalComparison) -> String {
    if comparison.bit_exact {
        "bit-exact".to_owned()
    } else if comparison.min_snr_db().is_infinite() {
        "equal, shifted".to_owned()
    } else {
        format!("{:.1} dB", comparison.min_snr_db())
    }
}

fn decoder_row(case: &ConformanceCase, outcome: &CaseOutcome) -> (Verdict, String) {
    let name = case
        .clip
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let prefix = format!("| {name} | {} | {} |", case.stream, case.codec_name);
    match outcome {
        CaseOutcome::Passed(comparison) => (
            Verdict::Passes,
            format!(
                "{prefix} passes | {} | {} | {} |",
                comparison.lag,
                comparison.frame_difference,
                snr(comparison)
            ),
        ),
        CaseOutcome::Failed { comparison, reason } => (
            Verdict::Fails,
            format!(
                "{prefix} fails: {reason} | {} | {} | {} |",
                comparison.lag,
                comparison.frame_difference,
                snr(comparison)
            ),
        ),
        CaseOutcome::Unsupported => (
            Verdict::Unsupported,
            format!("{prefix} no native decoder | | | |"),
        ),
        CaseOutcome::Error(reason) => (Verdict::Fails, format!("{prefix} error: {reason} | | | |")),
    }
}

fn encoder_row(case: &EncoderCase, outcome: &EncoderOutcome) -> (Verdict, String) {
    let bit_rate = case
        .bit_rate
        .map(|rate| format!("{} kbit/s", rate / 1000))
        .unwrap_or_default();
    let prefix = format!(
        "| {} | {} | {} | {bit_rate} | {} |",
        case.codec.ffmpeg_name(),
        case.spec.channels,
        case.spec.sample_rate,
        case.signal.name()
    );
    let measured = |round_trip: &RoundTrip| match round_trip {
        RoundTrip::Lossless(comparison) => format!("{} | | | | | |", snr(comparison)),
        RoundTrip::Lossy(lossy) => format!(
            "{} | {} | {:.1} dB | {:.1} dB | {:.0} kbit/s | {:.0} kbit/s |",
            snr(&lossy.ours),
            snr(&lossy.ffmpeg),
            lossy.ours.worst_block_snr_db,
            lossy.ffmpeg.worst_block_snr_db,
            lossy.bit_rate / 1000.0,
            lossy.ffmpeg_bit_rate / 1000.0
        ),
    };
    match outcome {
        EncoderOutcome::Passed(round_trip) => (
            Verdict::Passes,
            format!("{prefix} passes | {}", measured(round_trip)),
        ),
        EncoderOutcome::Failed { round_trip, reason } => (
            Verdict::Fails,
            format!("{prefix} fails: {reason} | {}", measured(round_trip)),
        ),
        EncoderOutcome::Unsupported => (
            Verdict::Unsupported,
            format!("{prefix} no native encoder | | | | | | |"),
        ),
        EncoderOutcome::Error(reason) => (
            Verdict::Fails,
            format!("{prefix} error: {reason} | | | | | | |"),
        ),
    }
}

/// A summary cell from a family's verdicts and whether it is enabled.
fn summary_cell(verdicts: &[Verdict], enabled: bool) -> String {
    let state = if verdicts.is_empty() {
        "untested"
    } else if verdicts.contains(&Verdict::Fails) {
        "fails"
    } else if verdicts
        .iter()
        .all(|verdict| *verdict == Verdict::Unsupported)
    {
        "none"
    } else {
        "passes"
    };
    match (enabled, state) {
        (true, "passes") => "enabled".to_owned(),
        (true, other) => format!("enabled, {other}"),
        (false, other) => other.to_owned(),
    }
}

/// A case's codec family, verdict and table row.
type Row = (Option<&'static str>, Verdict, String);

/// The summary table's rows, one per family.
fn summary(decoders: &[Row], encoders: &[Row]) -> String {
    let verdicts = |rows: &[Row], family: &str| -> Vec<Verdict> {
        rows.iter()
            .filter(|(row_family, ..)| *row_family == Some(family))
            .map(|(_, verdict, _)| *verdict)
            .collect()
    };
    let mut text = String::new();
    for family in foxden_audio::FAMILIES {
        let decoder = summary_cell(
            &verdicts(decoders, family),
            foxden_audio::is_family_enabled(CodecDirection::Decode, family),
        );
        let encoder = summary_cell(
            &verdicts(encoders, family),
            foxden_audio::is_family_enabled(CodecDirection::Encode, family),
        );
        let _ = writeln!(text, "| {family} | {decoder} | {encoder} |");
    }
    text
}

/// The first line of `ffmpeg -version` up to its copyright.
fn ffmpeg_version(ffmpeg: &Path) -> String {
    let output = Command::new(ffmpeg)
        .arg("-version")
        .output()
        .expect("ffmpeg runs");
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next().unwrap_or_default();
    first
        .split(" Copyright")
        .next()
        .unwrap_or(first)
        .trim()
        .to_owned()
}

fn document(ffmpeg: &Path) -> String {
    let mut decoders: Vec<Row> = Vec::new();
    let mut cases = ConformanceCase::in_folder(&repository().join("testdata/codecs"));
    cases.extend(ConformanceCase::in_folder(
        &repository().join("testdata/media"),
    ));
    for case in cases {
        let family = AudioCodec::from_ffmpeg_name(&case.codec_name).map(AudioCodec::family);
        let (verdict, row) = decoder_row(&case, &case.run(ffmpeg, &foxden_audio::open_decoder));
        decoders.push((family, verdict, row));
    }
    let mut encoders: Vec<Row> = Vec::new();
    for case in encoder_cases() {
        let scratch = tempfile::tempdir().expect("scratch");
        let outcome = case.run(ffmpeg, &foxden_audio::open_encoder, scratch.path());
        let (verdict, row) = encoder_row(&case, &outcome);
        encoders.push((Some(case.codec.family()), verdict, row));
    }
    let mut text = String::from("# Codec status\n\n");
    let _ = write!(
        text,
        "Generated by `cargo xtask codec-status` from the conformance harness\n\
         (ADR 0040); do not edit. Reference: {}.\n\n## Summary\n\n\
         A codec family is enabled (`foxden_audio::is_enabled`) only when all its\n\
         cases pass; \"none\" means no native codec yet.\n\n\
         | Codec | Decoder | Encoder |\n| --- | --- | --- |\n",
        ffmpeg_version(ffmpeg)
    );
    text.push_str(&summary(&decoders, &encoders));
    text.push_str(
        "\n## Decoders\n\nEach audio stream of the Matroska and MP4 clips in `testdata/codecs` and\n\
         `testdata/media`, decoded natively and compared with jellyfin-ffmpeg's decode. Lag and\n\
         length are in frames (ours against jellyfin-ffmpeg's).\n\n\
         | Clip | Stream | Codec | Result | Lag | Length | Worst channel |\n\
         | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for (_, _, row) in &decoders {
        let _ = writeln!(text, "{row}");
    }
    text.push_str(
        "\n## Encoders\n\nA test signal (48 kHz, 3 s) through the native encoder and back\n\
         through jellyfin-ffmpeg. Lossless codecs must come back bit-exact. Lossy\n\
         codecs run beside jellyfin-ffmpeg's own encoder at the same bit rate and\n\
         must be undamaged, not alike: its lag, a length within a frame of its\n\
         length, the worst channel within 3 dB and the worst 1024-frame block\n\
         within 6 dB of its own, at most 10 % above the target or its bit rate,\n\
         and at least 4 times real time (thread CPU time, not shown).\n\n\
         | Codec | Channels | Rate | Bit rate | Signal | Result | Ours | jellyfin-ffmpeg | Ours, worst block | jellyfin-ffmpeg, worst block | Ours, measured | jellyfin-ffmpeg, measured |\n\
         | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for (_, _, row) in &encoders {
        let _ = writeln!(text, "{row}");
    }
    text
}

#[test]
fn codec_status_document_is_current() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let path = repository().join("docs/codec-status.md");
    let text = document(&ffmpeg);
    if std::env::var_os("UPDATE_CODEC_STATUS").is_some() {
        std::fs::write(&path, &text).expect("write docs/codec-status.md");
        return;
    }
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        current == text,
        "docs/codec-status.md is out of date; run `cargo xtask codec-status`.\n{text}"
    );
}
