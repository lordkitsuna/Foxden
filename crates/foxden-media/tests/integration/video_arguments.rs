//! Video arguments as Jellyfin's `EncodingHelper` and
//! `DynamicHlsController` build them for software encodes, and their
//! output from jellyfin-ffmpeg (skipped when it is not installed here).

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MediaSource;
use foxden_media::encoder_preset::EncoderPreset;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_media::video_arguments::VideoArguments;
use foxden_media::video_encoding_settings::DeinterlaceMethod;
use foxden_media::video_encoding_settings::ToneMapping;
use foxden_media::video_encoding_settings::VideoEncodingSettings;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;

const FFMPEG_VERSION: [u32; 3] = [7, 1, 4];
const SDR: &str = "setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709";
const X264: &str = "-x264opts:0 subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0";

fn hevc_1080p() -> MediaStream {
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("hevc".to_owned());
    video.profile = Some("Main".to_owned());
    video.bit_rate = Some(8_000_000);
    video.video.width = Some(1920);
    video.video.height = Some(1080);
    video.video.real_frame_rate = Some(23.976);
    video.video.average_frame_rate = Some(23.976);
    video
}

fn request() -> EncodingRequest {
    let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
    request.video_codec = Some("h264".to_owned());
    request.audio_codec = Some("aac".to_owned());
    request
}

fn job_of(
    streams: Vec<MediaStream>,
    request: EncodingRequest,
    kind: TranscodingJobKind,
) -> EncodingJob {
    let mut source = MediaSource::new("abc".to_owned());
    source.container = Some("mkv".to_owned());
    source.run_time_ticks = Some(130_000_000);
    source.streams = streams;
    let permissions = TranscodePermissions {
        video: true,
        audio: true,
    };
    EncodingJob::new(
        request,
        source,
        true,
        kind,
        "m3u8",
        permissions,
        EncoderOptions::default(),
    )
}

fn arguments(job: &EncodingJob) -> VideoArguments<'_> {
    VideoArguments {
        job,
        settings: VideoEncodingSettings::default(),
        ffmpeg_version: &FFMPEG_VERSION,
    }
}

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

/// A 4 Mb/s H.264 encode of an 8 Mb/s HEVC source, High 4.1.
fn high_41() -> EncodingRequest {
    let mut request = request();
    request.video_bit_rate = Some(4_000_000);
    request.profile = Some("high".to_owned());
    request.level = Some("41".to_owned());
    request
}

#[test]
fn hls_encode() {
    let job = job_of(vec![hevc_1080p()], high_41(), TranscodingJobKind::Hls);
    assert!(!job.copies_video());
    assert_eq!(job.output_video_bitrate, Some(4_000_000));
    assert_eq!(
        (job.request.max_width, job.request.max_height),
        (Some(1280), None),
        "4 Mb/s at 24 fps is 5 Mb/s at 30: 1280 wide"
    );
    let expected = format!(
        "-codec:v:0 libx264 -preset veryfast -crf 23 -maxrate 4000000 -bufsize 8000000 -profile:v:0 high -level 41 {X264} -force_key_frames:0 expr:gte(t,n_forced*6) -sc_threshold:v:0 0 -vf {SDR},scale=trunc(min(max(iw\\,ih*a)\\,1280)/2)*2:trunc(ow/a/2)*2,format=yuv420p"
    );
    assert_eq!(arguments(&job).hls(6, false, "mp4"), words(&expected));
    let event = arguments(&job).hls(6, true, "ts");
    assert!(
        event
            .windows(2)
            .any(|pair| pair == ["-preset", "superfast"]),
        "{event:?}"
    );
    assert!(event.ends_with(&words("-flags -global_header")));
    let pinned = VideoArguments {
        settings: VideoEncodingSettings {
            encoder_preset: Some(EncoderPreset::Medium),
            x264_reference_frames: Some(1),
            ..VideoEncodingSettings::default()
        },
        ..arguments(&job)
    };
    let words = pinned.hls(6, false, "mp4");
    assert!(
        words
            .windows(2)
            .any(|pair| pair[0] == "-x264opts:0" && pair[1].ends_with(":ref=1")),
        "the reference frames pinned for preset changes: {words:?}"
    );
}

#[test]
fn progressive_encode() {
    let mut request = high_41();
    request.max_framerate = Some(20.0);
    let job = job_of(vec![hevc_1080p()], request, TranscodingJobKind::Progressive);
    let video = arguments(&job);
    let expected = format!(
        "-codec:v:0 libx264 -force_key_frames expr:gte(t,n_forced*5) -vf fps=20,{SDR},scale=trunc(min(max(iw\\,ih*a)\\,1280)/2)*2:trunc(ow/a/2)*2,format=yuv420p -preset superfast -crf 23 -maxrate 4000000 -bufsize 8000000 -r 20 -profile:v:0 high -level 41 {X264}"
    );
    assert_eq!(
        video.progressive("libx264", "mkv", EncoderPreset::Superfast),
        words(&expected)
    );
}

#[test]
fn copies() {
    let mut h264 = hevc_1080p();
    h264.codec = Some("h264".to_owned());
    h264.profile = Some("High".to_owned());
    h264.level = Some(41.0);
    let job = job_of(vec![h264], request(), TranscodingJobKind::Hls);
    assert!(job.copies_video());
    assert_eq!(
        arguments(&job).hls(6, false, "mp4"),
        words("-codec:v:0 copy -bsf:v h264_mp4toannexb -start_at_zero")
    );
}

#[test]
fn profiles_and_levels() {
    let quality = |profile: &str, level: &str| {
        let mut request = request();
        request.profile = Some(profile.to_owned());
        request.level = Some(level.to_owned());
        let job = job_of(vec![hevc_1080p()], request, TranscodingJobKind::Hls);
        let words = arguments(&job).quality("libx264", EncoderPreset::Veryfast);
        let value = |name: &str| {
            words
                .iter()
                .position(|word| word == name)
                .map(|position| words[position + 1].clone())
        };
        (value("-profile:v:0"), value("-level"))
    };
    let some = |text: &str| Some(text.to_owned());
    assert_eq!(
        quality("Constrained Baseline", "30"),
        (some("baseline"), some("30"))
    );
    assert_eq!(
        quality("high10", "52"),
        (some("high"), some("51")),
        "x264 High 10 becomes High"
    );
    assert_eq!(quality("extended", "-1"), (some("main"), some("51")));
    assert_eq!(quality("ProgressiveHigh", "40"), (some("high"), some("40")));
    assert_eq!(quality("weird", "abc"), (None, None));
}

#[test]
fn scaling() {
    // Fixed sizes become ceilings (`EnforceResolutionLimit`); a bit rate
    // above the source's keeps them.
    let scale = |width, height, max_width, max_height| {
        let mut request = request();
        request.video_bit_rate = Some(20_000_000);
        request.width = width;
        request.height = height;
        request.max_width = max_width;
        request.max_height = max_height;
        let job = job_of(vec![hevc_1080p()], request, TranscodingJobKind::Hls);
        arguments(&job).filters()[1].clone()
    };
    let chain = |scale: &str| format!("{SDR},{scale},format=yuv420p");
    let both = chain(
        "scale=trunc(min(max(iw\\,ih*a)\\,min(1280\\,720*a))/2)*2:trunc(min(max(iw/a\\,ih)\\,min(1280/a\\,720))/2)*2",
    );
    assert_eq!(scale(Some(1280), Some(720), None, None), both);
    assert_eq!(scale(None, None, Some(1280), Some(720)), both);
    assert_eq!(
        scale(Some(640), None, None, None),
        chain("scale=trunc(min(max(iw\\,ih*a)\\,640)/2)*2:trunc(ow/a/2)*2")
    );
    assert_eq!(
        scale(None, None, None, Some(720)),
        chain("scale=trunc(oh*a/2)*2:min(max(iw/a\\,ih)\\,720)")
    );
    assert_eq!(
        scale(None, None, None, None),
        chain(
            "scale=trunc(min(max(iw\\,ih*a)\\,min(1920\\,1080*a))/2)*2:trunc(min(max(iw/a\\,ih)\\,min(1920/a\\,1080))/2)*2"
        ),
        "the source's size"
    );
}

#[test]
fn mjpeg_scales_by_the_display_aspect_ratio() {
    let mut request = request();
    request.video_codec = Some("mjpeg".to_owned());
    request.video_bit_rate = Some(20_000_000);
    request.max_width = Some(640);
    let job = job_of(vec![hevc_1080p()], request, TranscodingJobKind::Hls);
    assert_eq!(arguments(&job).encoder(), "mjpeg");
    let chain = arguments(&job).filters()[1].clone();
    assert!(
        chain.contains("ih*(a*sar)") && chain.contains("ow/(a*sar)/2"),
        "Jellyfin's (a*sar) for mjpeg: {chain}"
    );
    assert!(!chain.contains("ih*a\\"), "no plain aspect ratio: {chain}");
}

#[test]
fn x265_fast_options_need_a_preset() {
    let job = job_of(vec![hevc_1080p()], high_41(), TranscodingJobKind::Hls);
    let x265_params = |preset: Option<EncoderPreset>| {
        let video = VideoArguments {
            settings: VideoEncodingSettings {
                encoder_preset: preset,
                ..VideoEncodingSettings::default()
            },
            ..arguments(&job)
        };
        let words = video.quality("libx265", EncoderPreset::Veryfast);
        let position = words
            .iter()
            .position(|word| word == "-x265-params:0")
            .expect("x265 options");
        words[position + 1].clone()
    };
    assert!(
        !x265_params(None).contains("subme=3"),
        "no preset set: Jellyfin's comparison is false"
    );
    assert!(
        x265_params(Some(EncoderPreset::Veryfast)).contains(":subme=3:merange=25"),
        "a preset below ultrafast"
    );
    assert!(
        !x265_params(Some(EncoderPreset::Ultrafast)).contains("subme=3"),
        "ultrafast"
    );
}

#[test]
fn no_bit_rate_requested() {
    // Jellyfin's 0 normalises to the smallest width (clients always ask
    // for a bit rate).
    let job = job_of(vec![hevc_1080p()], request(), TranscodingJobKind::Hls);
    assert_eq!(job.output_video_bitrate, Some(0));
    assert_eq!(job.request.max_width, Some(416));
}

fn tools() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    dir.join("ffmpeg").exists().then_some(dir)
}

/// ffprobe's `entries` for the first video stream, as sorted
/// `key=value` lines (MPEG-TS repeats them under its program).
fn probe(tools: &Path, file: &Path, entries: &str) -> String {
    let output = Command::new(tools.join("ffprobe"))
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-of",
            "default=nw=1",
        ])
        .args(["-show_entries", entries])
        .arg(file)
        .output()
        .expect("ffprobe runs");
    let mut lines: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines.dedup();
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn encode(tools: &Path, input: &[&str], video: &[String], output: &Path) {
    let status = Command::new(tools.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(input)
        .args(video)
        .args(["-an", "-f", "mpegts"])
        .arg(output)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "{video:?}");
}

#[test]
fn hls_encode_runs() {
    let Some(tools) = tools() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let job = job_of(vec![hevc_1080p()], high_41(), TranscodingJobKind::Hls);
    let video = arguments(&job).hls(6, false, "ts");
    let output = temp.path().join("out.ts");
    let input = [
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=1920x1080:rate=24000/1001:duration=13",
    ];
    encode(&tools, &input, &video, &output);
    let facts = probe(
        &tools,
        &output,
        "stream=codec_name,profile,level,width,height",
    );
    assert_eq!(
        facts,
        "codec_name=h264\nheight=720\nlevel=41\nprofile=High\nwidth=1280\n"
    );
    let frames = Command::new(tools.join("ffprobe"))
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-skip_frame",
            "nokey",
        ])
        .args(["-show_entries", "frame=pts_time", "-of", "csv=p=0"])
        .arg(&output)
        .output()
        .expect("ffprobe runs");
    let starts: Vec<f64> = String::from_utf8_lossy(&frames.stdout)
        .lines()
        .map(|line| {
            line.split(',')
                .next()
                .unwrap_or_default()
                .parse::<f64>()
                .expect("a time")
        })
        .collect();
    let relative: Vec<i64> = starts
        .iter()
        .map(|time| ((time - starts[0]) * 10.0).round() as i64)
        .collect();
    assert_eq!(
        relative,
        [0, 60, 120],
        "a keyframe every 6 s and nowhere else"
    );
}

/// A fixture's streams as a scan stores them.
fn fixture_streams(name: &str) -> Vec<MediaStream> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name);
    let result = foxden_probe::probe_file(&path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path: &path,
    };
    foxden_probe::media_info(&result, &file).streams
}

#[test]
fn fixtures_encode() {
    let Some(tools) = tools() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let media = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media");

    // Interlaced 24 fps: bwdif at double rate gives 48 progressive frames.
    let mut request = request();
    request.allow_video_stream_copy = false;
    let job = job_of(
        fixture_streams("h264_interlaced.mp4"),
        request.clone(),
        TranscodingJobKind::Progressive,
    );
    let settings = VideoEncodingSettings {
        deinterlace_method: DeinterlaceMethod::Bwdif,
        deinterlace_double_rate: true,
        ..VideoEncodingSettings::default()
    };
    let video = VideoArguments {
        settings,
        ..arguments(&job)
    };
    let words = video.progressive("libx264", "ts", EncoderPreset::Superfast);
    assert!(
        words.iter().any(|word| word.contains("bwdif=1:-1:0")),
        "{words:?}"
    );
    let input_path = media.join("h264_interlaced.mp4");
    let output = temp.path().join("deinterlaced.ts");
    encode(
        &tools,
        &["-i", &input_path.to_string_lossy()],
        &words,
        &output,
    );
    let facts = probe(&tools, &output, "stream=field_order,r_frame_rate");
    assert_eq!(facts, "field_order=progressive\nr_frame_rate=48/1\n");

    // Rotated 160x90 shows as 90x160: 64 wide keeps the portrait shape.
    request.max_width = Some(64);
    let job = job_of(
        fixture_streams("h264_rotated.mp4"),
        request,
        TranscodingJobKind::Progressive,
    );
    let words = arguments(&job).progressive("libx264", "ts", EncoderPreset::Superfast);
    let input_path = media.join("h264_rotated.mp4");
    let output = temp.path().join("rotated.ts");
    encode(
        &tools,
        &["-i", &input_path.to_string_lossy()],
        &words,
        &output,
    );
    assert_eq!(
        probe(&tools, &output, "stream=width,height"),
        "height=112\nwidth=64\n"
    );
}

/// A 10-bit 1080p HEVC stream with `transfer` (PQ or HLG) in BT.2020.
fn hdr_1080p(transfer: &str) -> MediaStream {
    let mut video = hevc_1080p();
    video.profile = Some("Main 10".to_owned());
    video.video.pixel_format = Some("yuv420p10le".to_owned());
    video.video.color_transfer = Some(transfer.to_owned());
    video.video.color_primaries = Some("bt2020".to_owned());
    video.video.color_space = Some("bt2020nc".to_owned());
    video
}

fn tone_mapping_job(stream: MediaStream, tonemapx: bool) -> EncodingJob {
    let mut source = MediaSource::new("abc".to_owned());
    source.container = Some("mkv".to_owned());
    source.run_time_ticks = Some(130_000_000);
    source.streams = vec![stream];
    let permissions = TranscodePermissions {
        video: true,
        audio: true,
    };
    let encoders = EncoderOptions {
        tonemapx,
        ..EncoderOptions::default()
    };
    EncodingJob::new(
        high_41(),
        source,
        true,
        TranscodingJobKind::Hls,
        "m3u8",
        permissions,
        encoders,
    )
}

/// The `-vf` value of `words`.
fn video_filters(words: &[String]) -> String {
    let position = words.iter().position(|word| word == "-vf").expect("-vf");
    words[position + 1].clone()
}

#[test]
fn hdr_is_tone_mapped_with_tonemapx() {
    let scale = "scale=trunc(min(max(iw\\,ih*a)\\,1280)/2)*2:trunc(ow/a/2)*2";
    let pq = tone_mapping_job(hdr_1080p("smpte2084"), true);
    assert_eq!(
        video_filters(&arguments(&pq).hls(6, false, "mp4")),
        format!(
            "setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc,{scale},tonemapx=tonemap=bt2390:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p"
        )
    );
    let hlg = tone_mapping_job(hdr_1080p("arib-std-b67"), true);
    let tuned = VideoArguments {
        settings: VideoEncodingSettings {
            tone_mapping: ToneMapping {
                algorithm: "hable",
                desat: 0.5,
                peak: 1000.0,
                param: 0.3,
                range: Some("tv"),
            },
            ..VideoEncodingSettings::default()
        },
        ..arguments(&hlg)
    };
    assert_eq!(
        video_filters(&tuned.hls(6, false, "mp4")),
        format!(
            "setparams=color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc,{scale},tonemapx=tonemap=hable:desat=0.5:peak=1000:t=bt709:m=bt709:p=bt709:format=yuv420p:param=0.3:range=tv"
        )
    );
    let without = tone_mapping_job(hdr_1080p("smpte2084"), false);
    assert_eq!(
        video_filters(&arguments(&without).hls(6, false, "mp4")),
        format!("{SDR},{scale},format=yuv420p"),
        "no tonemapx in this ffmpeg"
    );
    let mut eight_bit = hdr_1080p("smpte2084");
    eight_bit.video.pixel_format = Some("yuv420p".to_owned());
    let eight_bit = tone_mapping_job(eight_bit, true);
    assert_eq!(
        video_filters(&arguments(&eight_bit).hls(6, false, "mp4")),
        format!("{SDR},{scale},format=yuv420p"),
        "8-bit sources are not tone mapped"
    );
}

#[test]
fn subtitle_paths_with_quotes_and_colons_reach_ffmpeg() {
    let Some(tools) = tools() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("it's: here");
    std::fs::create_dir_all(&folder).expect("folder");
    let subtitle = folder.join("a'b:c.srt");
    std::fs::write(&subtitle, "1\n00:00:00,000 --> 00:00:01,000\nHello\n").expect("srt");
    let escaped =
        foxden_media::video_arguments::escape_subtitle_filter_path(&subtitle.to_string_lossy());
    let fonts =
        foxden_media::video_arguments::escape_subtitle_filter_path(&folder.to_string_lossy());
    let filter = format!("subtitles=f='{escaped}':fontsdir='{fonts}'");
    let output = Command::new(tools.join("ffmpeg"))
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=64x36:d=0.5",
            "-vf",
            &filter,
        ])
        .args(["-f", "null", "-"])
        .output()
        .expect("ffmpeg runs");
    assert!(
        output.status.success(),
        "{filter}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn progressive_burn_in_shifts_subtitles_and_audio() {
    let mut subtitle = MediaStream::new(2, MediaStreamType::Subtitle);
    subtitle.codec = Some("subrip".to_owned());
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some("ac3".to_owned());
    audio.audio.channels = Some(2);
    let mut request = high_41();
    request.subtitle_stream_index = Some(2);
    request.subtitle_method = foxden_media::device_profile::SubtitleDeliveryMethod::Encode;
    // 12.5 s rounds half to even: 12.
    request.start_time_ticks = Some(125_000_000);
    let mut job = job_of(
        vec![hevc_1080p(), audio, subtitle],
        request,
        TranscodingJobKind::Progressive,
    );
    job.text_subtitle_file = Some(foxden_media::encoding_job::TextSubtitleFile {
        path: PathBuf::from("/cache/2.srt"),
        charset: Some("windows-1252".to_owned()),
        fonts: PathBuf::from("/data/attachments/ab/abc"),
    });
    let filters =
        video_filters(&arguments(&job).progressive("libx264", "ts", EncoderPreset::Superfast));
    assert!(
        filters.ends_with(",format=yuv420p,subtitles=f='/cache/2.srt':fontsdir='/data/attachments/ab/abc',setpts=PTS -12/TB"),
        "no charenc for an embedded track: {filters}"
    );
    let audio = foxden_media::audio_arguments::AudioArguments {
        job: &job,
        settings: foxden_media::audio_arguments::AudioEncodingSettings::default(),
        ffmpeg_version: &FFMPEG_VERSION,
    };
    assert_eq!(audio.filters(), ["-af", "asetpts=PTS-12/TB"]);

    job.request.copy_timestamps = true;
    let filters =
        video_filters(&arguments(&job).progressive("libx264", "ts", EncoderPreset::Superfast));
    assert!(
        filters.ends_with("fontsdir='/data/attachments/ab/abc'"),
        "timestamps copied: {filters}"
    );
}
