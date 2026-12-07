//! P12.4a: an HDR10 source played by an SDR client is tone mapped by
//! jellyfin-ffmpeg's `tonemapx` (skipped when it is not installed).

use crate::common;

use std::path::Path;
use std::process::Command;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use common::Fixture;
use sqlx::PgPool;
use tower::ServiceExt;

/// 10-bit HEVC in PQ and BT.2020, with HDR10 signalled.
const HDR10: [&str; 16] = [
    "-c:v",
    "libx265",
    "-preset",
    "ultrafast",
    "-pix_fmt",
    "yuv420p10le",
    "-color_primaries",
    "bt2020",
    "-color_trc",
    "smpte2084",
    "-colorspace",
    "bt2020nc",
    "-x265-params",
    "log-level=error:hdr10=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc",
    "-g",
    "50",
];

async fn fetch(f: &Fixture, uri: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, bytes.to_vec())
}

/// The video stream's codec, pixel format, transfer and primaries.
fn video_properties(bytes: &[u8], folder: &Path) -> String {
    let path = folder.join("out.ts");
    std::fs::write(&path, bytes).expect("write");
    let ffprobe = common::real_ffmpeg().expect("ffmpeg").ffprobe;
    let output = Command::new(ffprobe)
        .args(["-v", "error", "-select_streams", "v", "-show_entries"])
        .args([
            "stream=codec_name,pix_fmt,color_transfer,color_primaries",
            "-of",
            "csv=p=0",
        ])
        .arg(&path)
        .output()
        .expect("ffprobe runs");
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().next().unwrap_or_default().to_owned()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn hdr10_becomes_sdr_for_an_sdr_client(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_coded_source(temp.path(), 6, &HDR10)).await;
    let id = f.heat.id;
    let source = id.as_uuid().simple();
    let uri = format!(
        "/Videos/{id}/hls1/main/0.ts?MediaSourceId={source}&DeviceId=d&PlaySessionId=sdr&VideoCodec=h264&AudioCodec=aac&VideoBitrate=4000000&MaxAudioChannels=2&SegmentContainer=ts&SegmentLength=2&h264-rangetype=SDR&runtimeTicks=0&actualSegmentLengthTicks=20000000"
    );
    let (status, bytes) = fetch(&f, &uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}");
    assert_eq!(
        video_properties(&bytes, temp.path()),
        "h264,yuv420p,bt709,bt709"
    );
    let folder = f.data_path.parent().expect("data folder").join("log");
    let mut commands = String::new();
    for entry in std::fs::read_dir(folder).expect("log folder") {
        let log = std::fs::read_to_string(entry.expect("entry").path()).unwrap_or_default();
        commands.push_str(log.lines().next().unwrap_or_default());
    }
    assert!(
        commands
            .contains("setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc,")
            && commands.contains(
                ",tonemapx=tonemap=bt2390:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p"
            ),
        "{commands}"
    );
}
