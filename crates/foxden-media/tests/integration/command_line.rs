//! Whole ffmpeg command lines as Jellyfin builds them, and their output
//! from jellyfin-ffmpeg (skipped when it is not installed here).

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MediaProtocol;
use foxden_media::MediaSource;
use foxden_media::audio_arguments::AudioArguments;
use foxden_media::command_line::ChunkFiles;
use foxden_media::command_line::ChunkOutput;
use foxden_media::command_line::CommandLine;
use foxden_media::command_line::HlsOutput;
use foxden_media::command_line::TranscodeSettings;
use foxden_media::encoder_preset::EncoderPreset;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_media::video_arguments::VideoArguments;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;

const FFMPEG_VERSION: [u32; 3] = [7, 1, 4];
const MINUTE: i64 = 600_000_000;

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

fn streams() -> Vec<MediaStream> {
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("hevc".to_owned());
    video.bit_rate = Some(4_000_000);
    video.video.width = Some(1280);
    video.video.height = Some(720);
    video.video.real_frame_rate = Some(25.0);
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some("ac3".to_owned());
    audio.audio.channels = Some(6);
    audio.audio.channel_layout = Some("5.1".to_owned());
    vec![video, audio]
}

struct Setup {
    streams: Vec<MediaStream>,
    path: String,
    runtime: i64,
    video: bool,
    kind: TranscodingJobKind,
    request: EncodingRequest,
}

impl Setup {
    fn new(kind: TranscodingJobKind) -> Self {
        let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
        request.video_codec = Some("h264".to_owned());
        request.audio_codec = Some("aac".to_owned());
        request.video_bit_rate = Some(1_500_000);
        request.max_audio_channels = Some(2);
        request.segment_container = Some("mp4".to_owned());
        Self {
            streams: streams(),
            path: "/media/movie.mkv".to_owned(),
            runtime: 20 * MINUTE,
            video: true,
            kind,
            request,
        }
    }

    fn job(&self) -> EncodingJob {
        let mut source = MediaSource::new("abc".to_owned());
        source.path = Some(self.path.clone());
        source.container = Some("mkv".to_owned());
        source.run_time_ticks = Some(self.runtime);
        source.streams = self.streams.clone();
        let permissions = TranscodePermissions {
            video: true,
            audio: true,
        };
        EncodingJob::new(
            self.request.clone(),
            source,
            self.video,
            self.kind,
            "m3u8",
            permissions,
            EncoderOptions::default(),
        )
    }
}

fn line<'a>(job: &'a EncodingJob, settings: &'a TranscodeSettings) -> CommandLine<'a> {
    CommandLine {
        job,
        settings,
        ffmpeg_version: &FFMPEG_VERSION,
    }
}

fn hls_output(playlist: &Path, start_number: i64) -> HlsOutput<'_> {
    HlsOutput {
        playlist,
        segment_length: 6,
        event_playlist: false,
        start_number,
    }
}

#[test]
fn hls_fmp4_line() {
    let settings = TranscodeSettings::default();
    let job = Setup::new(TranscodingJobKind::Hls).job();
    let playlist = Path::new("/t/abc.m3u8");
    let built = line(&job, &settings).hls(hls_output(playlist, 0));
    let video = VideoArguments {
        job: &job,
        settings: settings.video,
        ffmpeg_version: &FFMPEG_VERSION,
    };
    let audio = AudioArguments {
        job: &job,
        settings: settings.audio,
        ffmpeg_version: &FFMPEG_VERSION,
    };
    let mut expected = words(
        "-analyzeduration 200M -probesize 1G -i file:/media/movie.mkv -map_metadata -1 -map_chapters -1 -threads 0 -map 0:0 -map 0:1 -map -0:s",
    );
    expected.extend(video.hls(6, false, "mp4"));
    expected.extend(audio.hls());
    expected.extend(words(
        "-copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename abc-1.mp4 -start_number 0 -hls_segment_filename /t/abc%d.mp4 -hls_playlist_type vod -hls_list_size 0 -hls_segment_options movflags=+frag_discont -y /t/abc.m3u8",
    ));
    assert_eq!(built, expected);
}

#[test]
fn segment_parallel_chunk_lines() {
    let settings = TranscodeSettings::default();
    let job = Setup::new(TranscodingJobKind::Hls).job();
    let playlist = Path::new("/t/abc.m3u8");
    let chunk = ChunkOutput {
        start_ticks: 600_000_000,
        end_ticks: Some(1_200_000_000),
        threads: 4,
        files: ChunkFiles::Own,
    };
    let built = line(&job, &settings)
        .hls_chunk(hls_output(playlist, 10), chunk)
        .join(" ");
    assert!(
        built.starts_with(
            "-analyzeduration 200M -probesize 1G -ss 00:01:00.000 -i file:/media/movie.mkv "
        ),
        "an exact seek, no -noaccurate_seek: {built}"
    );
    assert!(built.contains(" -threads 4 "), "{built}");
    assert!(
        built.contains(" -to 00:02:00.000 -copypriorss 0 -copyts "),
        "{built}"
    );
    assert!(
        built.contains("-hls_fmp4_init_filename abc-1-chunk10.mp4 -start_number 10 "),
        "{built}"
    );
    assert!(built.ends_with(" -y /t/abc.chunk10.m3u8"), "{built}");
    let last = ChunkOutput {
        end_ticks: None,
        files: ChunkFiles::Shared,
        ..chunk
    };
    let built = line(&job, &settings)
        .hls_chunk(hls_output(playlist, 10), last)
        .join(" ");
    assert!(
        !built.contains(" -to "),
        "the last chunk runs to the end: {built}"
    );
    assert!(
        built.contains("-hls_fmp4_init_filename abc-1.mp4 "),
        "{built}"
    );
    assert!(built.ends_with(" -y /t/abc.m3u8"), "{built}");
    assert!(!built.contains("pools="), "x264 takes -threads: {built}");

    let mut hevc = Setup::new(TranscodingJobKind::Hls);
    hevc.request.video_codec = Some("hevc".to_owned());
    let hevc = hevc.job();
    let built = line(&hevc, &settings)
        .hls_chunk(hls_output(playlist, 10), chunk)
        .join(" ");
    let params = built
        .split(" -x265-params:0 ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or_else(|| panic!("x265 options: {built}"));
    assert!(
        params.ends_with(":pools=4"),
        "x265's pool is the worker's share: {params}"
    );
}

#[test]
fn seeking() {
    let settings = TranscodeSettings::default();
    let mut setup = Setup::new(TranscodingJobKind::Hls);
    setup.request.start_time_ticks = Some(10 * MINUTE);
    let encode = setup.job();
    assert_eq!(
        line(&encode, &settings).fast_seek(Some("mp4")),
        words("-ss 00:10:00.000 -noaccurate_seek")
    );
    assert_eq!(
        line(&encode, &settings).fast_seek(Some("ts")),
        words("-ss 00:10:00.000")
    );
    setup.request.start_time_ticks = Some(19 * MINUTE + 590_000_000);
    let near_end = setup.job();
    assert_eq!(
        line(&near_end, &settings).fast_seek(Some("ts")),
        words("-ss 00:19:55.000"),
        "never within 5 s of the end"
    );
    setup.runtime = 30 * 60 * MINUTE;
    setup.request.start_time_ticks = Some(25 * 60 * MINUTE + 1_234_567);
    let long = setup.job();
    assert_eq!(
        line(&long, &settings).fast_seek(Some("ts")),
        words("-ss 25:00:00.123"),
        "past a day"
    );

    let mut remux = Setup::new(TranscodingJobKind::Hls);
    remux.streams[0].codec = Some("h264".to_owned());
    remux.streams[0].profile = Some("High".to_owned());
    remux.streams[0].level = Some(40.0);
    remux.request.start_time_ticks = Some(10 * MINUTE);
    remux.request.video_bit_rate = None;
    let job = remux.job();
    assert!(job.copies_video());
    let modifier = line(&job, &settings).input_modifier(Some("mp4"));
    assert_eq!(
        modifier,
        words(
            "-analyzeduration 200M -probesize 1G -ss 00:10:00.500 -noaccurate_seek -fflags +genpts"
        ),
        "half a second on for remuxes, and generated timestamps"
    );
    let progressive = Setup {
        kind: TranscodingJobKind::Progressive,
        ..remux
    }
    .job();
    assert_eq!(
        line(&progressive, &settings).fast_seek(None),
        words("-ss 00:10:00.000")
    );
}

#[test]
fn external_audio_and_threads() {
    let settings = TranscodeSettings::default();
    let mut setup = Setup::new(TranscodingJobKind::Hls);
    let mut external = MediaStream::new(2, MediaStreamType::Audio);
    external.codec = Some("aac".to_owned());
    external.is_external = true;
    external.path = Some("/media/movie.en.m4a".to_owned());
    external.audio.channels = Some(2);
    setup.streams.insert(0, external);
    setup.streams[1].index = 1;
    setup.streams[2].index = 2;
    setup.streams[0].index = 0;
    setup.request.audio_stream_index = Some(0);
    setup.request.video_stream_index = Some(1);
    setup.request.start_time_ticks = Some(MINUTE);
    setup.request.cpu_core_limit = Some(1);
    let job = setup.job();
    let command = line(&job, &settings);
    assert_eq!(
        command.inputs(Some("ts")),
        words("-i file:/media/movie.mkv -ss 00:01:00.000 -i file:/media/movie.en.m4a")
    );
    assert_eq!(
        command.map(),
        words("-map 0:0 -map 1:0 -map -0:s"),
        "positions in their own files"
    );
    assert_eq!(command.threads(), 1);
}

/// A remote input and its separate audio open only network protocols
/// (audit, 2026-12-22), and give up on a read after 30 seconds without
/// data (audit, 2026-12-25).
#[test]
fn remote_inputs_are_limited_to_network_protocols() {
    let settings = TranscodeSettings::default();
    let mut setup = Setup::new(TranscodingJobKind::Hls);
    let mut external = MediaStream::new(2, MediaStreamType::Audio);
    external.codec = Some("aac".to_owned());
    external.is_external = true;
    external.path = Some("https://tube.example/audio.m3u8".to_owned());
    setup.streams.insert(0, external);
    setup.streams[0].index = 0;
    setup.streams[1].index = 1;
    setup.streams[2].index = 2;
    setup.request.audio_stream_index = Some(0);
    setup.request.video_stream_index = Some(1);
    setup.path = "https://tube.example/video.m3u8".to_owned();
    let mut job = setup.job();
    job.media_source.protocol = MediaProtocol::Http;
    let whitelist =
        "-rw_timeout 30000000 -protocol_whitelist http,https,tcp,tls,crypto,hls,httpproxy";
    assert_eq!(
        line(&job, &settings).inputs(None),
        words(&format!(
            "{whitelist} -i https://tube.example/video.m3u8 {whitelist} -i https://tube.example/audio.m3u8"
        ))
    );
}

#[test]
fn progressive_lines() {
    let settings = TranscodeSettings::default();
    let job = Setup::new(TranscodingJobKind::Progressive).job();
    let built =
        line(&job, &settings).progressive_video(Path::new("/t/out.mp4"), EncoderPreset::Superfast);
    assert!(
        built.ends_with(&words(
            "-f mp4 -movflags frag_keyframe+empty_moov+delay_moov -y /t/out.mp4"
        )),
        "{built:?}"
    );
    let mkv =
        line(&job, &settings).progressive_video(Path::new("/t/out.mkv"), EncoderPreset::Superfast);
    assert!(!mkv.contains(&"-movflags".to_owned()));

    let mut music = Setup::new(TranscodingJobKind::Progressive);
    music.video = false;
    music.streams.remove(0);
    music.streams[0].index = 0;
    music.request.audio_codec = Some("mp3".to_owned());
    let job = music.job();
    assert_eq!(
        line(&job, &settings).progressive_audio(Path::new("/t/out.mp3"), "mp3"),
        words(
            "-analyzeduration 200M -probesize 1G -i file:/media/movie.mkv -threads 0 -vn -ab 256000 -ac 2 -acodec libmp3lame -id3v2_version 3 -write_id3v1 1 -y /t/out.mp3"
        )
    );
    music.request.audio_codec = Some("aac".to_owned());
    let job = music.job();
    let m4a = line(&job, &settings).progressive_audio(Path::new("/t/out.m4a"), "m4a");
    assert!(
        m4a.windows(2)
            .any(|pair| pair == ["-movflags", "empty_moov+delay_moov"]),
        "{m4a:?}"
    );
}

fn tools() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    dir.join("ffmpeg").exists().then_some(dir)
}

/// A 20 s 640x360 HEVC + 5.1 AC-3 Matroska file and its streams as a scan
/// stores them.
fn source(tools: &Path, folder: &Path) -> (PathBuf, Vec<MediaStream>, Option<i64>) {
    let path = folder.join("source.mkv");
    let status = Command::new(tools.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=25:duration=20",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=20,pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0",
        ])
        .args([
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-x265-params",
            "log-level=error",
        ])
        .args(["-c:a", "ac3"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is made");
    let result = foxden_probe::probe_file(&path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path: &path,
    };
    let info = foxden_probe::media_info(&result, &file);
    (path, info.streams, info.run_time_ticks)
}

fn run(tools: &Path, arguments: &[String]) {
    let output = Command::new(tools.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error"])
        .args(arguments)
        .output()
        .expect("ffmpeg runs");
    assert!(
        output.status.success(),
        "{arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// ffprobe's `entries` as sorted, unique `key=value` lines.
fn probe(tools: &Path, file: &Path, entries: &str) -> Vec<String> {
    let output = Command::new(tools.join("ffprobe"))
        .args([
            "-v",
            "error",
            "-of",
            "default=nw=1",
            "-show_entries",
            entries,
        ])
        .arg(file)
        .output()
        .expect("ffprobe runs");
    let mut lines: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines.dedup();
    lines
}

fn setup_for(
    path: &Path,
    streams: Vec<MediaStream>,
    runtime: Option<i64>,
    kind: TranscodingJobKind,
) -> Setup {
    let mut setup = Setup::new(kind);
    setup.path = path.to_string_lossy().into_owned();
    setup.streams = streams;
    setup.runtime = runtime.expect("a run time");
    setup
}

#[test]
fn hls_fmp4_runs() {
    let Some(tools) = tools() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let (path, streams, runtime) = source(&tools, temp.path());
    let settings = TranscodeSettings::default();

    // fMP4 from the start: a header and 6 s H.264 + stereo AAC segments.
    let fmp4 = temp.path().join("fmp4");
    std::fs::create_dir(&fmp4).expect("folder");
    let job = setup_for(&path, streams, runtime, TranscodingJobKind::Hls).job();
    let playlist = fmp4.join("abc.m3u8");
    run(&tools, &line(&job, &settings).hls(hls_output(&playlist, 0)));
    let text = std::fs::read_to_string(&playlist).expect("playlist");
    assert!(text.contains("#EXT-X-MAP:URI=\"abc-1.mp4\""), "{text}");
    let segments: Vec<&str> = text
        .lines()
        .filter(|line| line.ends_with(".mp4") && !line.starts_with('#'))
        .collect();
    assert_eq!(segments, ["abc0.mp4", "abc1.mp4", "abc2.mp4", "abc3.mp4"]);
    let joined = fmp4.join("joined.mp4");
    let mut bytes = std::fs::read(fmp4.join("abc-1.mp4")).expect("header");
    bytes.extend(std::fs::read(fmp4.join("abc1.mp4")).expect("segment"));
    std::fs::write(&joined, bytes).expect("joined");
    let facts = probe(&tools, &joined, "stream=codec_name,channels,width,height");
    assert_eq!(
        facts,
        [
            "channels=2",
            "codec_name=aac",
            "codec_name=h264",
            "height=360",
            "width=640"
        ]
    );
}

/// The first time of each `stream` packet in `file`, in seconds.
fn first_packet(tools: &Path, file: &Path, stream: &str) -> f64 {
    let output = Command::new(tools.join("ffprobe"))
        .args(["-v", "error", "-select_streams", stream])
        .args(["-show_entries", "packet=pts_time", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .expect("ffprobe runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim_end_matches(',').parse::<f64>().ok())
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn copied_audio_starts_with_its_chunk() {
    let Some(tools) = tools() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    // One keyframe in the first 10 s: the chunk from 6 s seeks to 0.
    let (path, streams, runtime) = source(&tools, temp.path());
    let settings = TranscodeSettings::default();
    let mut setup = setup_for(&path, streams, runtime, TranscodingJobKind::Hls);
    setup.request.segment_container = Some("ts".to_owned());
    setup.request.audio_codec = Some("ac3".to_owned());
    setup.request.max_audio_channels = Some(6);
    let job = setup.job();
    let playlist = temp.path().join("abc.m3u8");
    let chunk = ChunkOutput {
        start_ticks: 60_000_000,
        end_ticks: Some(120_000_000),
        threads: 2,
        files: ChunkFiles::Own,
    };
    let arguments = line(&job, &settings).hls_chunk(hls_output(&playlist, 1), chunk);
    assert!(
        arguments.join(" ").contains("-codec:a:0 copy"),
        "the audio is copied: {arguments:?}"
    );
    run(&tools, &arguments);
    let segment = temp.path().join("abc1.ts");
    let video = first_packet(&tools, &segment, "v:0");
    let audio = first_packet(&tools, &segment, "a:0");
    // Copied packets from the keyframe before the seek would start 6 s
    // early and repeat the previous chunk's sound; one AC-3 frame (32 ms)
    // either side is a join.
    assert!(
        (audio - video).abs() < 0.04,
        "the audio starts with the video: audio {audio} s, video {video} s"
    );
}

#[test]
fn hls_ts_seek_runs() {
    let Some(tools) = tools() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let (path, streams, runtime) = source(&tools, temp.path());
    let settings = TranscodeSettings::default();

    // MPEG-TS from 12 s as segment 2: timestamps kept from the source
    // (-copyts).
    let ts = temp.path().join("ts");
    std::fs::create_dir(&ts).expect("folder");
    let mut setup = setup_for(&path, streams, runtime, TranscodingJobKind::Hls);
    setup.request.segment_container = Some("ts".to_owned());
    setup.request.start_time_ticks = Some(120_000_000);
    let job = setup.job();
    let playlist = ts.join("abc.m3u8");
    run(&tools, &line(&job, &settings).hls(hls_output(&playlist, 2)));
    let text = std::fs::read_to_string(&playlist).expect("playlist");
    let first = text
        .lines()
        .find(|line| line.ends_with(".ts"))
        .expect("a segment");
    assert_eq!(first, "abc2.ts");
    let start = probe(&tools, &ts.join("abc2.ts"), "format=start_time");
    let seconds: f64 = start[0]
        .trim_start_matches("start_time=")
        .parse()
        .expect("a time");
    // `-max_delay 5000000` makes the MPEG-TS muxer add 10 s, as in
    // Jellyfin's own segments.
    assert!(
        (21.9..22.1).contains(&seconds),
        "the seek point plus 10 s: {seconds}"
    );
    let keyframe = Command::new(tools.join("ffprobe"))
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-read_intervals",
            "%+#1",
        ])
        .args(["-show_entries", "frame=key_frame", "-of", "csv=p=0"])
        .arg(ts.join("abc2.ts"))
        .output()
        .expect("ffprobe runs");
    assert!(
        String::from_utf8_lossy(&keyframe.stdout).starts_with('1'),
        "a keyframe first"
    );
}

#[test]
fn progressive_runs() {
    let Some(tools) = tools() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let (path, streams, runtime) = source(&tools, temp.path());
    let settings = TranscodeSettings::default();
    let job = setup_for(
        &path,
        streams.clone(),
        runtime,
        TranscodingJobKind::Progressive,
    )
    .job();
    for name in ["out.mp4", "out.mkv", "out.ts"] {
        let output = temp.path().join(name);
        run(
            &tools,
            &line(&job, &settings).progressive_video(&output, EncoderPreset::Superfast),
        );
        let facts = probe(&tools, &output, "stream=codec_name,channels");
        assert_eq!(
            facts,
            ["channels=2", "codec_name=aac", "codec_name=h264"],
            "{name}"
        );
    }
    let mut music = setup_for(&path, streams, runtime, TranscodingJobKind::Progressive);
    music.video = false;
    for (codec, name, expected) in [
        ("mp3", "out.mp3", "codec_name=mp3"),
        ("aac", "out.m4a", "codec_name=aac"),
    ] {
        music.request.audio_codec = Some(codec.to_owned());
        let job = music.job();
        let output = temp.path().join(name);
        let container = name.rsplit('.').next().unwrap_or_default();
        run(
            &tools,
            &line(&job, &settings).progressive_audio(&output, container),
        );
        assert_eq!(
            probe(&tools, &output, "stream=codec_name,channels"),
            ["channels=2", expected],
            "{name}"
        );
    }
}

/// Every frame's presentation time in `file`'s first video stream, in
/// order.
fn video_times(tools: &Path, file: &Path) -> Vec<f64> {
    let output = Command::new(tools.join("ffprobe"))
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "packet=pts_time", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .expect("ffprobe runs");
    let mut times: Vec<f64> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim_end_matches(',').parse::<f64>().ok())
        .collect();
    times.sort_by(f64::total_cmp);
    times
}

#[test]
fn first_and_second_chunks_join() {
    let Some(tools) = tools() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let (path, streams, runtime) = source(&tools, temp.path());
    let settings = TranscodeSettings::default();
    let mut setup = setup_for(&path, streams, runtime, TranscodingJobKind::Hls);
    setup.request.segment_container = Some("ts".to_owned());
    let job = setup.job();
    let playlist = temp.path().join("abc.m3u8");
    let mut chunks = Vec::new();
    for (number, start) in [(0, 0), (1, 60_000_000)] {
        let chunk = ChunkOutput {
            start_ticks: start,
            end_ticks: Some(start + 60_000_000),
            threads: 2,
            files: ChunkFiles::Own,
        };
        run(
            &tools,
            &line(&job, &settings).hls_chunk(hls_output(&playlist, number), chunk),
        );
        chunks.push(video_times(
            &tools,
            &temp.path().join(format!("abc{number}.ts")),
        ));
    }
    let (first, second) = (&chunks[0], &chunks[1]);
    assert_eq!(first.len(), 150, "6 s at 25 fps");
    let last = first.last().copied().unwrap_or_default();
    let next = second.first().copied().unwrap_or_default();
    // B-frames put the first chunk's decode times below zero; the TS
    // muxer moved it 80 ms later, onto the second chunk's first frames.
    assert!(
        (next - last - 0.04).abs() < 0.001,
        "one frame from the first chunk's last ({last} s) to the second's first ({next} s)"
    );
}
