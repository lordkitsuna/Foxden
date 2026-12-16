//! The decoder harness (P17.1b, ADR 0040) on the probe fixtures: the
//! native PCM decoder is bit-exact with jellyfin-ffmpeg, a decoder that
//! adds noise or drops samples fails, and streams without a native
//! decoder are reported as such. Running cases needs jellyfin-ffmpeg
//! (`JELLYFIN_FFMPEG_DIR` or the dev environment's tools folder); without
//! it they are skipped.

use std::path::PathBuf;

use foxden_audio::AudioCodec;
use foxden_audio::AudioDecoder;
use foxden_audio::AudioError;
use foxden_audio::DecoderConfig;
use foxden_audio::PcmBuffer;
use foxden_media::conformance_case::CaseOutcome;
use foxden_media::conformance_case::ConformanceCase;

fn media_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media")
}

fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

fn case(name: &str) -> ConformanceCase {
    ConformanceCase::in_folder(&media_dir())
        .into_iter()
        .find(|case| case.clip.ends_with(name))
        .unwrap_or_else(|| panic!("no case for {name}"))
}

/// The native decoder with a change to its output.
struct Altered {
    inner: Box<dyn AudioDecoder>,
    change: fn(&PcmBuffer) -> PcmBuffer,
}

impl AudioDecoder for Altered {
    fn codec(&self) -> AudioCodec {
        self.inner.codec()
    }

    fn decode(&mut self, packet: &[u8]) -> Result<PcmBuffer, AudioError> {
        let pcm = self.inner.decode(packet)?;
        Ok((self.change)(&pcm))
    }
}

fn altered(
    change: fn(&PcmBuffer) -> PcmBuffer,
) -> impl Fn(&DecoderConfig) -> Result<Box<dyn AudioDecoder>, AudioError> {
    move |config| {
        let inner = foxden_audio::open_decoder(config)?;
        Ok(Box::new(Altered { inner, change }) as Box<dyn AudioDecoder>)
    }
}

#[test]
fn lists_the_audio_streams_of_demuxable_clips() {
    let cases = ConformanceCase::in_folder(&media_dir());
    let named = |name: &str, stream: usize, codec: &str| {
        cases.iter().any(|case| {
            case.clip.ends_with(name) && case.stream == stream && case.codec_name == codec
        })
    };
    assert!(named("pcm_s24le.mka", 0, "pcm_s24le"), "{cases:#?}");
    assert!(named("pcm_twos.mov", 0, "pcm_s16be"), "{cases:#?}");
    assert!(named("hevc_ac3_flac.mkv", 2, "flac"), "{cases:#?}");
    assert!(
        !cases.iter().any(|case| case.clip.ends_with("vorbis.ogg")),
        "Ogg is not demuxed natively"
    );
}

#[test]
fn native_pcm_is_bit_exact() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    for name in ["pcm_s24le.mka", "pcm_twos.mov"] {
        let outcome = case(name).run(&ffmpeg, &foxden_audio::open_decoder);
        let CaseOutcome::Passed(comparison) = outcome else {
            panic!("{name}: {outcome:?}");
        };
        assert!(comparison.bit_exact, "{name}: {comparison:?}");
        assert!(comparison.compared_frames > 1000, "{name}: {comparison:?}");
    }
}

#[test]
fn altered_output_fails() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let pcm = case("pcm_s24le.mka");
    let noisy = altered(|pcm| {
        let samples = pcm.samples().iter().map(|sample| sample + 1e-6).collect();
        PcmBuffer::from_interleaved(pcm.spec(), samples)
    });
    let outcome = pcm.run(&ffmpeg, &noisy);
    assert!(
        matches!(&outcome, CaseOutcome::Failed { reason, .. } if reason.contains("not bit-exact")),
        "{outcome:?}"
    );
    let short = altered(|pcm| {
        let channels = usize::from(pcm.spec().channels);
        PcmBuffer::from_interleaved(pcm.spec(), pcm.samples()[channels..].to_vec())
    });
    let outcome = pcm.run(&ffmpeg, &short);
    assert!(matches!(outcome, CaseOutcome::Failed { .. }), "{outcome:?}");
}

#[test]
fn codecs_without_a_native_decoder_are_unsupported() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    // symphonia declines AAC 5.1, so it stays on ffmpeg.
    let outcome = case("aac_51.m4a").run(&ffmpeg, &foxden_audio::open_decoder);
    assert_eq!(outcome, CaseOutcome::Unsupported);
}
