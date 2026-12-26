//! ASP.NET's `PhysicalFileResult` with range processing (Jellyfin
//! `FileStreamResponseHelpers.GetStaticFileResult`), after .NET 9's
//! `FileResultHelper` and `RangeHelper`: `Last-Modified` (no `ETag`),
//! conditional requests, single byte ranges, `HEAD`.

use std::any::Any;
use std::borrow::Cow;
use std::io;
use std::io::SeekFrom;
use std::path::Path;
use std::pin::Pin;
use std::task::Context;
use std::task::Poll;

use axum::body::Body;
use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::http::header::HeaderName;
use axum::response::Response;
use chrono::DateTime;
use chrono::SubsecRound;
use chrono::Utc;
use foxden_os::readahead;
use tokio::io::AsyncRead;
use tokio::io::ReadBuf;

use crate::ApiError;
use crate::playback::flac_picture_fix::FlacPictureFix;

/// `PreconditionState`, in ASP.NET's order: the greatest state wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Precondition {
    Unspecified,
    NotModified,
    ShouldProcess,
    Failed,
}

/// A byte range of the file, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub first: u64,
    pub last: u64,
}

impl ByteRange {
    #[must_use]
    pub const fn byte_count(self) -> u64 {
        self.last - self.first + 1
    }
}

/// What to answer: status, headers and the part of the file to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePlan {
    pub status: StatusCode,
    pub headers: Vec<(HeaderName, String)>,
    /// `None`: no body.
    pub body: Option<ByteRange>,
}

/// The file's facts the answer depends on.
#[derive(Debug, Clone, Copy)]
pub struct FileFacts<'a> {
    pub length: u64,
    pub modified: DateTime<Utc>,
    pub content_type: &'a str,
    /// `FileDownloadName`: sent as an attachment with this name.
    pub download_name: Option<&'a str>,
}

/// `FileResultHelper.SetHeadersAndLog` with range processing on.
#[must_use]
pub fn plan(
    method: &Method,
    request: &HeaderMap,
    file: FileFacts<'_>,
    now: DateTime<Utc>,
) -> FilePlan {
    let modified = file.modified.trunc_subsecs(0);
    let state = precondition(request, modified, now.trunc_subsecs(0));
    let mut headers = vec![(header::LAST_MODIFIED, http_date(modified))];
    let status = match state {
        Precondition::NotModified => Some(StatusCode::NOT_MODIFIED),
        Precondition::Failed => Some(StatusCode::PRECONDITION_FAILED),
        Precondition::Unspecified | Precondition::ShouldProcess => None,
    };
    if let Some(status) = status {
        return FilePlan {
            status,
            headers,
            body: None,
        };
    }
    headers.push((header::CONTENT_TYPE, file.content_type.to_owned()));
    if let Some(name) = file.download_name.filter(|name| !name.is_empty()) {
        headers.push((header::CONTENT_DISPOSITION, attachment(name)));
    }
    headers.push((header::ACCEPT_RANGES, "bytes".to_owned()));
    let is_head = method == Method::HEAD;
    let may_range = (is_head || method == Method::GET) && if_range_valid(request, modified);
    let range = if may_range {
        requested_range(request, file.length)
    } else {
        RangeRequest::None
    };
    ranged(headers, range, file.length, is_head)
}

/// The answer once the range request is known.
fn ranged(
    mut headers: Vec<(HeaderName, String)>,
    range: RangeRequest,
    length: u64,
    is_head: bool,
) -> FilePlan {
    let (status, body) = match range {
        RangeRequest::None => {
            headers.push((header::CONTENT_LENGTH, length.to_string()));
            let whole = (length > 0).then(|| ByteRange {
                first: 0,
                last: length - 1,
            });
            (StatusCode::OK, whole)
        }
        RangeRequest::Unsatisfiable => {
            headers.push((header::CONTENT_RANGE, format!("bytes */{length}")));
            headers.push((header::CONTENT_LENGTH, "0".to_owned()));
            return FilePlan {
                status: StatusCode::RANGE_NOT_SATISFIABLE,
                headers,
                body: None,
            };
        }
        RangeRequest::Range(range) => {
            let content_range = format!("bytes {}-{}/{length}", range.first, range.last);
            headers.push((header::CONTENT_RANGE, content_range));
            headers.push((header::CONTENT_LENGTH, range.byte_count().to_string()));
            (StatusCode::PARTIAL_CONTENT, Some(range))
        }
    };
    let body = body.filter(|_| !is_head);
    FilePlan {
        status,
        headers,
        body,
    }
}

/// `GetPreconditionState` without an entity tag: only the date headers
/// count, and dates in the future are ignored.
fn precondition(request: &HeaderMap, modified: DateTime<Utc>, now: DateTime<Utc>) -> Precondition {
    let past = |name: HeaderName| header_date(request, &name).filter(|date| *date <= now);
    let modified_since = match past(header::IF_MODIFIED_SINCE) {
        Some(since) if since < modified => Precondition::ShouldProcess,
        Some(_) => Precondition::NotModified,
        None => Precondition::Unspecified,
    };
    let unmodified_since = match past(header::IF_UNMODIFIED_SINCE) {
        Some(since) if since >= modified => Precondition::ShouldProcess,
        Some(_) => Precondition::Failed,
        None => Precondition::Unspecified,
    };
    modified_since.max(unmodified_since)
}

/// `IfRangeValid`: a date older than the file drops the range; an entity
/// tag cannot mismatch, as the file has none.
fn if_range_valid(request: &HeaderMap, modified: DateTime<Utc>) -> bool {
    header_date(request, &header::IF_RANGE).is_none_or(|date| modified <= date)
}

/// `RangeHelper.ParseRange` and `NormalizeRange`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeRequest {
    /// No range, an invalid one or several: the whole file.
    None,
    Unsatisfiable,
    Range(ByteRange),
}

fn requested_range(request: &HeaderMap, length: u64) -> RangeRequest {
    let mut values = request.get_all(header::RANGE).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return RangeRequest::None;
    };
    let Ok(text) = value.to_str() else {
        return RangeRequest::None;
    };
    if text.is_empty() || text.contains(',') {
        return RangeRequest::None;
    }
    let Some((first, last)) = parse_range(text) else {
        return RangeRequest::None;
    };
    if length == 0 {
        return RangeRequest::Unsatisfiable;
    }
    match (first, last) {
        (Some(first), _) if first >= length => RangeRequest::Unsatisfiable,
        (Some(first), last) => {
            let last = last.filter(|last| *last < length).unwrap_or(length - 1);
            RangeRequest::Range(ByteRange { first, last })
        }
        (None, Some(0) | None) => RangeRequest::Unsatisfiable,
        (None, Some(suffix)) => {
            let bytes = suffix.min(length);
            RangeRequest::Range(ByteRange {
                first: length - bytes,
                last: length - 1,
            })
        }
    }
}

/// `RangeHeaderValue` with one item: `<unit>=<from>-[<to>]` or
/// `<unit>=-<suffix>`; any token as the unit, as ASP.NET does not check
/// it; `from` past `to` is invalid.
fn parse_range(text: &str) -> Option<(Option<u64>, Option<u64>)> {
    let (unit, spec) = text.split_once('=')?;
    let unit = unit.trim();
    let is_token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    if unit.is_empty() || !unit.chars().all(is_token) {
        return None;
    }
    let (from, to) = spec.trim().split_once('-')?;
    let number = |part: &str| -> Option<Option<u64>> {
        let part = part.trim();
        if part.is_empty() {
            return Some(None);
        }
        if !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse::<u64>().ok().map(Some)
    };
    let (from, to) = (number(from)?, number(to)?);
    match (from, to) {
        (None, None) => None,
        (Some(from), Some(to)) if from > to => None,
        range => Some(range),
    }
}

/// `ContentDispositionHeaderValue("attachment")` with `SetHttpFileName`:
/// `filename` with characters outside printable ASCII replaced by `_`
/// (per UTF-16 unit) and quoted unless a token, and `filename*` in RFC
/// 5987 form.
#[must_use]
pub fn attachment(name: &str) -> String {
    let mut plain = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            ' '..='~' => plain.push(c),
            _ => plain.push_str(if c.len_utf16() == 2 { "__" } else { "_" }),
        }
    }
    let is_token = !plain.is_empty() && plain.chars().all(is_token_char);
    let quoted_name = if is_token {
        plain
    } else {
        format!("\"{}\"", plain.replace('\\', "\\\\").replace('"', "\\\""))
    };
    let mut encoded = String::from("UTF-8''");
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || "!#$&+-.^_`|~".contains(c) {
            encoded.push(c);
        } else {
            let mut bytes = [0_u8; 4];
            for byte in c.encode_utf8(&mut bytes).bytes() {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    format!("attachment; filename={quoted_name}; filename*={encoded}")
}

/// An RFC 7230 `tchar`.
fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c)
}

fn header_date(request: &HeaderMap, name: &HeaderName) -> Option<DateTime<Utc>> {
    let value = request.get(name)?.to_str().ok()?;
    DateTime::parse_from_rfc2822(value.trim())
        .ok()
        .map(|date| date.with_timezone(&Utc))
}

fn http_date(date: DateTime<Utc>) -> String {
    date.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// Sends `path` as `PhysicalFileResult` does, inert (`make_inert`): the
/// files sent are media, images and fonts, never pages.
///
/// # Errors
/// The file is missing (Jellyfin's `FileNotFoundException`: 404) or
/// cannot be read.
pub async fn physical_file(
    method: &Method,
    request: &HeaderMap,
    path: &Path,
    content_type: &str,
    download_name: Option<&str>,
) -> Result<Response, ApiError> {
    let file = ServedFile {
        path,
        content_type,
        download_name,
    };
    physical_file_keeping(method, request, file, Box::new(())).await
}

/// The file `physical_file` sends.
#[derive(Debug, Clone, Copy)]
pub struct ServedFile<'a> {
    pub path: &'a Path,
    pub content_type: &'a str,
    pub download_name: Option<&'a str>,
}

/// `physical_file` holding `keep_alive` until the body has been sent or
/// dropped (`Response.OnCompleted` work, such as ending a transcode
/// request, goes in its `Drop`).
///
/// # Errors
/// As `physical_file`.
pub async fn physical_file_keeping(
    method: &Method,
    request: &HeaderMap,
    file: ServedFile<'_>,
    keep_alive: Box<dyn Any + Send + Sync>,
) -> Result<Response, ApiError> {
    send_file(method, request, file, Links::Follow, keep_alive).await
}

/// `physical_file` for a file ffmpeg wrote (the transcode folder: HLS
/// segments, progressive outputs): `open_ffmpeg_output` opens it.
///
/// # Errors
/// As `physical_file`; a symbolic link or anything but a regular file
/// is missing (404).
pub async fn ffmpeg_output(
    method: &Method,
    request: &HeaderMap,
    file: ServedFile<'_>,
) -> Result<Response, ApiError> {
    send_file(method, request, file, Links::Refuse, Box::new(())).await
}

/// `ffmpeg_output` holding `keep_alive`, as `physical_file_keeping`.
///
/// # Errors
/// As `ffmpeg_output`.
pub async fn ffmpeg_output_keeping(
    method: &Method,
    request: &HeaderMap,
    file: ServedFile<'_>,
    keep_alive: Box<dyn Any + Send + Sync>,
) -> Result<Response, ApiError> {
    send_file(method, request, file, Links::Refuse, keep_alive).await
}

/// Opens `path`, a file ffmpeg wrote, to read: never through a symbolic
/// link (`O_NOFOLLOW`), and only a regular file (`O_NONBLOCK`, so a named
/// pipe does not hold the open). ffmpeg's sandbox makes neither
/// (`foxden_os::Confinement::write`), but with `FOXDEN_SANDBOX=off`, or
/// a kernel without Landlock, an exploited ffmpeg could plant a link to
/// any file the server can read; following it would hand that file to
/// whoever asks for the segment.
///
/// # Errors
/// `path` cannot be opened, is a link, or is not a regular file.
pub async fn open_ffmpeg_output(path: &Path) -> io::Result<tokio::fs::File> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;

        let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
        options.custom_flags(flags.bits().cast_signed());
    }
    let file = options.open(path).await?;
    if file.metadata().await?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ))
    }
}

/// The text of ffmpeg's output file `path` (a playlist), opened as
/// [`open_ffmpeg_output`] opens it.
///
/// # Errors
/// As [`open_ffmpeg_output`], or the file is not UTF-8.
pub async fn read_ffmpeg_text(path: &Path) -> io::Result<String> {
    use tokio::io::AsyncReadExt;

    let mut file = open_ffmpeg_output(path).await?;
    let mut text = String::new();
    file.read_to_string(&mut text).await?;
    Ok(text)
}

/// Whether a served file may be reached through a symbolic link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Links {
    /// Library files, fonts, images: a library may link its files in.
    Follow,
    /// ffmpeg's output (`open_ffmpeg_output`).
    Refuse,
}

/// `physical_file_keeping`, following links or not.
async fn send_file(
    method: &Method,
    request: &HeaderMap,
    file: ServedFile<'_>,
    links: Links,
    keep_alive: Box<dyn Any + Send + Sync>,
) -> Result<Response, ApiError> {
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncSeekExt;

    let ServedFile {
        path,
        content_type,
        download_name,
    } = file;
    let not_found = |_| ApiError::Exception(StatusCode::NOT_FOUND);
    // A library file is opened only for a body (not for `HEAD` or 304),
    // and only once it is known to be a file (not a pipe); ffmpeg's
    // output is opened first and checked as opened.
    let (opened, metadata) = match links {
        Links::Follow => (None, tokio::fs::metadata(path).await.map_err(not_found)?),
        Links::Refuse => {
            let opened = open_ffmpeg_output(path).await.map_err(not_found)?;
            let metadata = opened.metadata().await.map_err(not_found)?;
            (Some(opened), metadata)
        }
    };
    if !metadata.is_file() {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    let modified = metadata
        .modified()
        .map_or_else(|_| Utc::now(), DateTime::<Utc>::from);
    let facts = FileFacts {
        length: metadata.len(),
        modified,
        content_type,
        download_name,
    };
    let plan = plan(method, request, facts, Utc::now());
    let body = match plan.body {
        Some(range) => {
            let mut file = match opened {
                Some(opened) => opened,
                None => tokio::fs::File::open(path).await.map_err(not_found)?,
            };
            readahead::advise_sequential(&file);
            let is_flac = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("flac"));
            let fix = if is_flac {
                FlacPictureFix::read(&mut file).await
            } else {
                FlacPictureFix::default()
            };
            file.seek(SeekFrom::Start(range.first))
                .await
                .map_err(|error| ApiError::Internal(error.to_string()))?;
            let reader = KeepAlive {
                inner: fix.reader(file.take(range.byte_count()), range.first),
                _keep_alive: keep_alive,
            };
            body_from_reader(reader)
        }
        None => Body::empty(),
    };
    let mut response = Response::new(body);
    *response.status_mut() = plan.status;
    for (name, value) in plan.headers {
        let value =
            HeaderValue::from_str(&value).map_err(|error| ApiError::Internal(error.to_string()))?;
        response.headers_mut().insert(name, value);
    }
    make_inert(response.headers_mut());
    Ok(response)
}

/// How much a streamed file body reads at a time. `ReaderStream`'s
/// default, 4 KiB, makes each read a trip to tokio's blocking pool:
/// files were served at about 200 MB/s for 9 CPU seconds a GB, against
/// 2.9 GB/s and half a CPU second with 256 KiB (docs/performance.md).
const READ_CHUNK: usize = 256 * 1024;

/// A response body streaming `reader` in [`READ_CHUNK`] pieces.
pub fn body_from_reader<R>(reader: R) -> Body
where
    R: AsyncRead + Send + 'static,
{
    Body::from_stream(tokio_util::io::ReaderStream::with_capacity(
        reader, READ_CHUNK,
    ))
}

/// `File(bytes, contentType)` (`FileContentResult` without range
/// processing): the bytes with their type, nothing else.
///
/// # Errors
/// `content_type` is not a valid header value.
pub fn content(bytes: Vec<u8>, content_type: &str) -> Result<Response, ApiError> {
    let mut response = Response::new(Body::from(bytes));
    let value = HeaderValue::from_str(content_type)
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    response
        .headers_mut()
        .insert(axum::http::header::CONTENT_TYPE, value);
    Ok(response)
}

/// What a response made of a media file's bytes may be typed as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServedTypes {
    /// Audio and video (streams, segments).
    Media,
    /// Audio, video and images other than SVG (an item's file).
    MediaAndImages,
}

/// `content_type` when it is one of `allowed`, else
/// `application/octet-stream`. A client chooses a stream's container
/// (`stream.html`) and a library names its files: any other type (HTML,
/// XML, SVG, scripts) would let a browser open a media file's bytes as
/// a page of the server's origin. Players need only the audio and video
/// types, which stay as Jellyfin sends them.
#[must_use]
pub fn served_type(content_type: Cow<'static, str>, allowed: ServedTypes) -> Cow<'static, str> {
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let is_media = essence.starts_with("audio/") || essence.starts_with("video/");
    let is_image = essence.starts_with("image/") && essence != "image/svg+xml";
    let keep = match allowed {
        ServedTypes::Media => is_media,
        ServedTypes::MediaAndImages => is_media || is_image,
    };
    if keep {
        content_type
    } else {
        Cow::Borrowed(OCTET_STREAM)
    }
}

/// The type of bytes whose type is not known or not allowed.
const OCTET_STREAM: &str = "application/octet-stream";

/// Marks an answer whose bytes come from media files (streams, segments,
/// subtitles, attachments, uploaded logs) as never a page of the
/// server's origin: no type sniffing, and a sandbox without scripts if a
/// browser opens it. Players and `<img>` ignore both.
pub fn make_inert(headers: &mut HeaderMap) {
    headers.insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        axum::http::header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
}

/// Sends `bytes` made on request as `PhysicalFileResult` sends a file
/// with those bytes, modified at `modified` (inert, as `physical_file`).
///
/// # Errors
/// A header value is not valid (never for the types and dates used).
pub fn memory_file(
    method: &Method,
    request: &HeaderMap,
    bytes: Vec<u8>,
    content_type: &str,
    modified: DateTime<Utc>,
) -> Result<Response, ApiError> {
    let facts = FileFacts {
        length: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        modified,
        content_type,
        download_name: None,
    };
    let plan = plan(method, request, facts, Utc::now());
    let body = match plan.body {
        Some(range) => {
            // A view of the bytes, not a copy: a segment is megabytes.
            let bytes = Bytes::from(bytes);
            match (usize::try_from(range.first), usize::try_from(range.last)) {
                (Ok(first), Ok(last)) if first <= last && last < bytes.len() => {
                    Body::from(bytes.slice(first..=last))
                }
                _ => Body::empty(),
            }
        }
        None => Body::empty(),
    };
    let mut response = Response::new(body);
    *response.status_mut() = plan.status;
    for (name, value) in plan.headers {
        let value =
            HeaderValue::from_str(&value).map_err(|error| ApiError::Internal(error.to_string()))?;
        response.headers_mut().insert(name, value);
    }
    make_inert(response.headers_mut());
    Ok(response)
}

/// A reader that holds a value until it is dropped.
struct KeepAlive<R> {
    inner: R,
    _keep_alive: Box<dyn Any + Send + Sync>,
}

impl<R: AsyncRead + Unpin> AsyncRead for KeepAlive<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(context, buffer)
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderMap;
    use axum::http::HeaderValue;
    use axum::http::Method;
    use axum::http::StatusCode;
    use axum::http::header;
    use axum::http::header::HeaderName;
    use chrono::DateTime;
    use chrono::TimeZone;
    use chrono::Utc;

    use super::ByteRange;
    use super::FileFacts;
    use super::FilePlan;

    fn modified() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5)
            .single()
            .expect("date")
            + chrono::Duration::milliseconds(700)
    }

    fn answer(method: &Method, headers: &[(HeaderName, &str)], length: u64) -> FilePlan {
        let mut request = HeaderMap::new();
        for (name, value) in headers {
            request.append(name, HeaderValue::from_str(value).expect("value"));
        }
        let now = Utc
            .with_ymd_and_hms(2026, 6, 1, 0, 0, 0)
            .single()
            .expect("now");
        super::plan(
            method,
            &request,
            FileFacts {
                length,
                modified: modified(),
                content_type: "video/mp4",
                download_name: None,
            },
            now,
        )
    }

    fn header<'a>(plan: &'a FilePlan, name: &HeaderName) -> Option<&'a str> {
        plan.headers
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.as_str())
    }

    fn range(first: u64, last: u64) -> Option<ByteRange> {
        Some(ByteRange { first, last })
    }

    #[test]
    fn served_types() {
        use std::borrow::Cow;

        use super::ServedTypes;

        let served = |content_type: &'static str, allowed| {
            super::served_type(Cow::Borrowed(content_type), allowed)
        };
        for kept in ["video/x-matroska", "video/mp2t", "audio/flac", "Audio/MPEG"] {
            assert_eq!(served(kept, ServedTypes::Media), kept);
            assert_eq!(served(kept, ServedTypes::MediaAndImages), kept);
        }
        for active in [
            "text/html; charset=UTF-8",
            "application/xhtml+xml",
            "application/dash-patch+xml",
            "image/svg+xml",
            "text/javascript",
            "text/plain",
            "application/pdf",
        ] {
            assert_eq!(
                served(active, ServedTypes::MediaAndImages),
                "application/octet-stream",
                "{active}"
            );
        }
        assert_eq!(
            served("image/jpeg", ServedTypes::Media),
            "application/octet-stream"
        );
        assert_eq!(
            served("image/jpeg", ServedTypes::MediaAndImages),
            "image/jpeg"
        );
        assert_eq!(
            served("IMAGE/SVG+XML ; x=y", ServedTypes::MediaAndImages),
            "application/octet-stream"
        );
    }

    #[test]
    fn attachments() {
        for (name, expected) in [
            (
                "Heat.mkv",
                "attachment; filename=Heat.mkv; filename*=UTF-8''Heat.mkv",
            ),
            (
                "Heat (1995).mkv",
                "attachment; filename=\"Heat (1995).mkv\"; filename*=UTF-8''Heat%20%281995%29.mkv",
            ),
            (
                "Amélie.mkv",
                "attachment; filename=Am_lie.mkv; filename*=UTF-8''Am%C3%A9lie.mkv",
            ),
            (
                "a🎬b",
                "attachment; filename=a__b; filename*=UTF-8''a%F0%9F%8E%ACb",
            ),
            (
                r"a\b'c",
                "attachment; filename=\"a\\\\b'c\"; filename*=UTF-8''a%5Cb%27c",
            ),
        ] {
            assert_eq!(super::attachment(name), expected, "{name}");
        }
        let now = modified();
        for (name, expected) in [(Some("a.mkv"), true), (Some(""), false), (None, false)] {
            let facts = FileFacts {
                length: 1,
                modified: now,
                content_type: "video/mp4",
                download_name: name,
            };
            let plan = super::plan(&Method::GET, &HeaderMap::new(), facts, now);
            assert_eq!(
                header(&plan, &header::CONTENT_DISPOSITION).is_some(),
                expected,
                "{name:?}"
            );
        }
    }

    #[test]
    fn whole_file() {
        let full = answer(&Method::GET, &[], 1000);
        assert_eq!((full.status, full.body), (StatusCode::OK, range(0, 999)));
        assert_eq!(
            header(&full, &header::LAST_MODIFIED),
            Some("Fri, 02 Jan 2026 03:04:05 GMT")
        );
        assert_eq!(header(&full, &header::CONTENT_TYPE), Some("video/mp4"));
        assert_eq!(header(&full, &header::CONTENT_LENGTH), Some("1000"));
        assert_eq!(header(&full, &header::ACCEPT_RANGES), Some("bytes"));
        assert_eq!(header(&full, &header::ETAG), None);
        let head = answer(&Method::HEAD, &[], 1000);
        assert_eq!((head.status, head.body), (StatusCode::OK, None));
        assert_eq!(header(&head, &header::CONTENT_LENGTH), Some("1000"));
        assert_eq!(answer(&Method::GET, &[], 0).body, None, "empty file");
    }

    #[test]
    fn ranges() {
        // The requested range, and the bytes sent (`None`: 416).
        let cases = [
            ("bytes=0-99", Some((0, 99))),
            ("bytes=900-", Some((900, 999))),
            ("bytes=900-5000", Some((900, 999))),
            ("bytes=-100", Some((900, 999))),
            ("bytes=-5000", Some((0, 999))),
            (" Bytes = 5 - 5 ", Some((5, 5))),
            ("items=0-1", Some((0, 1))),
            ("bytes=1000-", None),
            ("bytes=-0", None),
        ];
        for (value, sent) in cases {
            let plan = answer(&Method::GET, &[(header::RANGE, value)], 1000);
            let content_range = header(&plan, &header::CONTENT_RANGE);
            match sent {
                Some((first, last)) => {
                    assert_eq!(
                        (plan.status, plan.body),
                        (StatusCode::PARTIAL_CONTENT, range(first, last)),
                        "{value}"
                    );
                    assert_eq!(
                        content_range,
                        Some(format!("bytes {first}-{last}/1000").as_str()),
                        "{value}"
                    );
                }
                None => {
                    assert_eq!(
                        (plan.status, plan.body),
                        (StatusCode::RANGE_NOT_SATISFIABLE, None),
                        "{value}"
                    );
                    assert_eq!(content_range, Some("bytes */1000"), "{value}");
                }
            }
        }
    }

    #[test]
    fn range_edges() {
        for ignored in [
            "bytes=0-1,5-6",
            "bytes=5-1",
            "bytes=a-b",
            "bytes=-",
            "by tes=0-1",
            "=0-1",
            "bytes=+5-6",
            "bytes 0-1",
        ] {
            let plan = answer(&Method::GET, &[(header::RANGE, ignored)], 1000);
            assert_eq!(
                (plan.status, plan.body),
                (StatusCode::OK, range(0, 999)),
                "{ignored}"
            );
            assert_eq!(header(&plan, &header::CONTENT_RANGE), None, "{ignored}");
        }
        let partial = answer(&Method::GET, &[(header::RANGE, "bytes=0-99")], 1000);
        assert_eq!(header(&partial, &header::CONTENT_LENGTH), Some("100"));
        let refused = answer(&Method::GET, &[(header::RANGE, "bytes=2000-")], 1000);
        assert_eq!(header(&refused, &header::CONTENT_LENGTH), Some("0"));
        let head = answer(&Method::HEAD, &[(header::RANGE, "bytes=0-9")], 1000);
        assert_eq!(
            (head.status, head.body),
            (StatusCode::PARTIAL_CONTENT, None)
        );
        let post = answer(&Method::POST, &[(header::RANGE, "bytes=0-9")], 1000);
        assert_eq!(post.status, StatusCode::OK, "ranges only for GET and HEAD");
        let twice = answer(
            &Method::GET,
            &[(header::RANGE, "bytes=0-1"), (header::RANGE, "bytes=2-3")],
            1000,
        );
        assert_eq!(twice.status, StatusCode::OK, "two Range headers");
        for range in ["bytes=0-1", "bytes=-5"] {
            let empty = answer(&Method::GET, &[(header::RANGE, range)], 0);
            assert_eq!(empty.status, StatusCode::RANGE_NOT_SATISFIABLE, "{range}");
        }
    }

    #[test]
    fn conditions() {
        let same = "Fri, 02 Jan 2026 03:04:05 GMT";
        let before = "Fri, 02 Jan 2026 03:04:04 GMT";
        let future = "Fri, 01 Jan 2027 00:00:00 GMT";
        let not_modified = answer(&Method::GET, &[(header::IF_MODIFIED_SINCE, same)], 1000);
        assert_eq!(
            (not_modified.status, not_modified.body),
            (StatusCode::NOT_MODIFIED, None)
        );
        assert_eq!(header(&not_modified, &header::CONTENT_TYPE), None);
        assert!(header(&not_modified, &header::LAST_MODIFIED).is_some());
        for (name, value, status) in [
            (header::IF_MODIFIED_SINCE, before, StatusCode::OK),
            (header::IF_MODIFIED_SINCE, future, StatusCode::OK),
            (header::IF_MODIFIED_SINCE, "garbage", StatusCode::OK),
            (header::IF_UNMODIFIED_SINCE, same, StatusCode::OK),
            (
                header::IF_UNMODIFIED_SINCE,
                before,
                StatusCode::PRECONDITION_FAILED,
            ),
            (header::IF_UNMODIFIED_SINCE, future, StatusCode::OK),
            (header::IF_NONE_MATCH, "\"x\"", StatusCode::OK),
            (header::IF_MATCH, "\"x\"", StatusCode::OK),
        ] {
            assert_eq!(
                answer(&Method::GET, &[(name.clone(), value)], 1000).status,
                status,
                "{name}: {value}"
            );
        }
        let both = [
            (header::IF_MODIFIED_SINCE, same),
            (header::IF_UNMODIFIED_SINCE, before),
        ];
        assert_eq!(
            answer(&Method::GET, &both, 1000).status,
            StatusCode::PRECONDITION_FAILED,
            "412 wins"
        );
    }

    #[test]
    fn if_range() {
        let same = "Fri, 02 Jan 2026 03:04:05 GMT";
        let before = "Fri, 02 Jan 2026 03:04:04 GMT";
        let ranged = |if_range: &str| {
            answer(
                &Method::GET,
                &[(header::RANGE, "bytes=0-9"), (header::IF_RANGE, if_range)],
                1000,
            )
            .status
        };
        assert_eq!(ranged(same), StatusCode::PARTIAL_CONTENT);
        assert_eq!(ranged(before), StatusCode::OK, "changed since");
        assert_eq!(
            ranged("\"etag\""),
            StatusCode::PARTIAL_CONTENT,
            "no entity tag to differ"
        );
        let checked = [
            (header::RANGE, "bytes=0-9"),
            (header::IF_MODIFIED_SINCE, before),
        ];
        assert_eq!(
            answer(&Method::GET, &checked, 1000).status,
            StatusCode::PARTIAL_CONTENT
        );
    }

    #[tokio::test]
    async fn memory_files_send_the_range_asked() {
        let send = |headers: &[(HeaderName, &str)]| {
            let mut request = HeaderMap::new();
            for (name, value) in headers {
                request.insert(name.clone(), HeaderValue::from_str(value).expect("value"));
            }
            super::memory_file(
                &Method::GET,
                &request,
                b"0123456789".to_vec(),
                "video/mp2t",
                modified(),
            )
            .expect("an answer")
        };
        let whole: &[(HeaderName, &str)] = &[];
        let part = [(header::RANGE, "bytes=2-4")];
        let tail = [(header::RANGE, "bytes=-3")];
        for (headers, status, body) in [
            (whole, StatusCode::OK, b"0123456789".as_slice()),
            (
                part.as_slice(),
                StatusCode::PARTIAL_CONTENT,
                b"234".as_slice(),
            ),
            (
                tail.as_slice(),
                StatusCode::PARTIAL_CONTENT,
                b"789".as_slice(),
            ),
        ] {
            let response = send(headers);
            assert_eq!(response.status(), status, "{headers:?}");
            let sent = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("the body");
            assert_eq!(sent.as_ref(), body, "{headers:?}");
        }
    }

    /// ffmpeg's output is opened only as a regular file, never through a
    /// symbolic link (audit, 2026-12-25).
    #[tokio::test]
    async fn ffmpeg_output_is_not_followed_through_links() {
        let folder = tempfile::tempdir().expect("a folder");
        let secret = folder.path().join("secret");
        std::fs::write(&secret, "secret").expect("a file");
        let segment = folder.path().join("0.ts");
        std::fs::write(&segment, "segment").expect("a segment");
        let link = folder.path().join("1.ts");
        std::os::unix::fs::symlink(&secret, &link).expect("a link");
        assert!(
            super::open_ffmpeg_output(&segment).await.is_ok(),
            "a regular file"
        );
        assert!(
            super::open_ffmpeg_output(&link).await.is_err(),
            "a link is refused"
        );
        assert!(
            super::open_ffmpeg_output(folder.path()).await.is_err(),
            "a folder is refused"
        );
    }
}
