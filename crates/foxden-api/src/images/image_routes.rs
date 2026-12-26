//! `ImageController`'s item image routes: the image list and the three
//! forms of `GET`/`HEAD` for one image.
//!
//! The image routes need no authentication (`<img>` tags send no token);
//! with a token, the item must be visible to that user, as Jellyfin's
//! `GetItemById(itemId, User.GetUserId())`.

use std::collections::hash_map::DefaultHasher;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use axum::body::Body;
use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::http::response::Builder;
use axum::response::Response;
use axum::routing;
use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_images::ImageSize;
use foxden_images::ProcessedImage;
use foxden_model::generated::enums::ImageFormat;
use foxden_model::generated::enums::ImageType;
use foxden_model::generated::objects::ImageInfo;
use foxden_providers::FetchError;
use foxden_providers::FetchedImage;
use foxden_providers::RemoteImageFetcher;
use foxden_providers::remote_paths;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryError;
use crate::QueryParams;
use crate::RequestAuth;
use crate::dto::image_tags;
use crate::http::file_response;
use crate::images::image_request;
use crate::images::image_request::ImageRequest;
use crate::images::image_service::ImageSource;
use crate::items::item_list;
use crate::rustpiped::rustpiped_routes;
use crate::users::user_checks;

/// The item image routes.
pub const IMAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/Images",
        endpoint: |filter| routing::on(filter, image_infos),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, item_image),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Items/{itemId}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, item_image),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, item_image_by_index),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Items/{itemId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, item_image_by_index),
    },
    ApiRoute {
        method: Method::GET,
        path: LEGACY_PATH,
        endpoint: |filter| routing::on(filter, item_image_legacy),
    },
    ApiRoute {
        method: Method::HEAD,
        path: LEGACY_PATH,
        endpoint: |filter| routing::on(filter, item_image_legacy),
    },
];

const LEGACY_PATH: &str = "/Items/{itemId}/Images/{imageType}/{imageIndex}/{tag}/{format}/{maxWidth}/{maxHeight}/{percentPlayed}/{unplayedCount}";

/// One image request: whose image, which, and how.
struct ImageCall {
    headers: HeaderMap,
    params: QueryParams,
    item_id: ItemId,
    kind: foxden_core::ImageType,
    request: ImageRequest,
}

/// `GET /Items/{itemId}/Images` (`GetItemImageInfos`).
async fn image_infos(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Response, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?);
    let Some(item) = item_list::visible_to_request_or_view(&state, &authorized.auth, id).await?
    else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    // Each image's size is a file system call: off the async workers.
    let remote = Arc::clone(&state.remote_images);
    let infos = tokio::task::spawn_blocking(move || image_info_list(&item, &remote))
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    negotiation.json(&infos)
}

/// Singular kinds first, then the indexed ones (backdrops...) in order.
fn image_info_list(item: &Item, remote: &RemoteImageFetcher) -> Vec<ImageInfo> {
    let mut infos = Vec::new();
    for image in item
        .images
        .iter()
        .filter(|image| !allows_multiple(image.kind))
    {
        infos.push(image_info(item, image, None, remote));
    }
    let mut multiple_kinds: Vec<foxden_core::ImageType> = Vec::new();
    for image in item
        .images
        .iter()
        .filter(|image| allows_multiple(image.kind))
    {
        if !multiple_kinds.contains(&image.kind) {
            multiple_kinds.push(image.kind);
        }
    }
    for kind in multiple_kinds {
        let of_kind = item.images.iter().filter(|image| image.kind == kind);
        for (index, image) in (0_i32..).zip(of_kind) {
            infos.push(image_info(item, image, Some(index), remote));
        }
    }
    infos
}

/// `GetImageInfo`: the file's length (an NFO URL's cached copy, 0 until
/// fetched), and the size and blurhash once read.
fn image_info(
    item: &Item,
    image: &ItemImage,
    index: Option<i32>,
    remote: &RemoteImageFetcher,
) -> ImageInfo {
    let file = if Path::new(&image.path).is_absolute() {
        Some(PathBuf::from(&image.path))
    } else {
        remote.cached(&image.path)
    };
    let size = file
        .and_then(|file| std::fs::metadata(file).ok())
        .map_or(0, |metadata| {
            i64::try_from(metadata.len()).unwrap_or(i64::MAX)
        });
    let known = image.width > 0 && image.height > 0;
    ImageInfo {
        path: Some(image.path.clone()),
        image_index: index,
        image_type: api_kind(image.kind),
        image_tag: Some(image_tags::image_tag(item, image)),
        size,
        blur_hash: image.blurhash.clone(),
        width: known.then_some(image.width),
        height: known.then_some(image.height),
    }
}

/// `BaseItem.AllowsMultipleImages`.
const fn allows_multiple(kind: foxden_core::ImageType) -> bool {
    matches!(
        kind,
        foxden_core::ImageType::Backdrop
            | foxden_core::ImageType::Screenshot
            | foxden_core::ImageType::Chapter
    )
}

fn api_kind(kind: foxden_core::ImageType) -> ImageType {
    kind.as_str().parse().expect("image type names match")
}

/// `GET`/`HEAD /Items/{itemId}/Images/{imageType}` (`GetItemImage`).
async fn item_image(
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((raw_id, raw_kind)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let call = ImageCall {
        headers,
        item_id: ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?),
        kind: route_kind(&raw_kind)?,
        request: ImageRequest::from_query(&params)?,
        params,
    };
    serve(&state, &auth, &negotiation, call).await
}

/// `GET`/`HEAD /Items/{itemId}/Images/{imageType}/{imageIndex}`.
async fn item_image_by_index(
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((raw_id, raw_kind, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let mut request = ImageRequest::from_query(&params)?;
    request.index = Some(route_number("imageIndex", &raw_index)?);
    let call = ImageCall {
        headers,
        item_id: ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?),
        kind: route_kind(&raw_kind)?,
        request,
        params,
    };
    serve(&state, &auth, &negotiation, call).await
}

/// The legacy route's path values: item, type, index, tag, format,
/// maximum width and height, played percentage, unplayed count.
type LegacyPath = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
);

/// `GET`/`HEAD` with the size and indicators in the path
/// (`GetItemImage2`).
async fn item_image_legacy(
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath(path): RoutePath<LegacyPath>,
) -> Result<Response, ApiError> {
    let (raw_id, raw_kind, index, tag, format, max_width, max_height, percent, unplayed) = path;
    let mut request = ImageRequest::from_query(&params)?;
    request.index = Some(route_number("imageIndex", &index)?);
    request.tag = Some(tag);
    request.format = Some(
        format
            .parse::<ImageFormat>()
            .map_err(|_| invalid_route("format", &format))?,
    );
    request.max_width = Some(route_number("maxWidth", &max_width)?);
    request.max_height = Some(route_number("maxHeight", &max_height)?);
    request.percent_played = Some(route_number("percentPlayed", &percent)?);
    request.unplayed_count = Some(route_number("unplayedCount", &unplayed)?);
    let call = ImageCall {
        headers,
        item_id: ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?),
        kind: route_kind(&raw_kind)?,
        request,
        params,
    };
    serve(&state, &auth, &negotiation, call).await
}

pub fn route_kind(raw: &str) -> Result<foxden_core::ImageType, ApiError> {
    let kind: ImageType = raw.parse().map_err(|_| invalid_route("imageType", raw))?;
    Ok(kind
        .as_str()
        .parse::<foxden_core::ImageType>()
        .expect("image type names match"))
}

pub fn route_number<T: std::str::FromStr>(name: &str, raw: &str) -> Result<T, ApiError> {
    raw.trim().parse().map_err(|_| invalid_route(name, raw))
}

fn invalid_route(name: &str, raw: &str) -> ApiError {
    ApiError::from(QueryError {
        name: name.to_owned(),
        value: raw.to_owned(),
    })
}

/// `GetImageInternal` and `GetImageResult`.
async fn serve(
    state: &AppState,
    auth: &RequestAuth,
    negotiation: &Negotiation,
    call: ImageCall,
) -> Result<Response, ApiError> {
    let Some(item) = item_list::visible_to_request_or_view(state, auth, call.item_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    serve_item(state, negotiation, &call.as_request(), call.kind, &item).await
}

/// `GetImageInternal` for `item`'s image of `kind` (at the request's
/// index).
///
/// # Errors
/// A query or the file fails.
pub async fn serve_item(
    state: &AppState,
    negotiation: &Negotiation,
    call: &ImageCallRef<'_>,
    kind: foxden_core::ImageType,
    item: &Item,
) -> Result<Response, ApiError> {
    let index = usize::try_from(call.request.index.unwrap_or(0)).ok();
    if kind == foxden_core::ImageType::Chapter {
        return serve_chapter(state, negotiation, call, item, index).await;
    }
    let image = index.and_then(|index| {
        item.images
            .iter()
            .filter(|image| image.kind == kind)
            .nth(index)
    });
    let copy = match image {
        Some(image) => local_copy(state, item, image).await?,
        None => None,
    };
    let (Some(image), Some(copy)) = (image, copy) else {
        let text = format!(
            "{} does not have an image of type {}",
            item.names.name,
            kind.as_str()
        );
        return user_checks::status_text(negotiation, StatusCode::NOT_FOUND, &text);
    };
    send_image(state, call, copy, image.date_modified).await
}

/// `item`'s chapter picture at `index` (`BaseItem.GetImageInfo`: from the
/// chapter's row).
async fn serve_chapter(
    state: &AppState,
    negotiation: &Negotiation,
    call: &ImageCallRef<'_>,
    item: &Item,
    index: Option<usize>,
) -> Result<Response, ApiError> {
    let image = match index {
        Some(index) => state.database.items().chapter_image(item.id, index).await?,
        None => None,
    };
    let Some(image) = image else {
        let text = format!("{} does not have an image of type Chapter", item.names.name);
        return user_checks::status_text(negotiation, StatusCode::NOT_FOUND, &text);
    };
    let path = if Path::new(&image.path).is_absolute() {
        PathBuf::from(&image.path)
    } else if let Some(path) = state.remote_images.cached(&image.path) {
        // A remote video's chapter picture (rustpiped, P20.9e).
        path
    } else {
        match fetch_remote(state, item, &image.path).await {
            Ok(fetched) => fetched.path,
            Err(FetchError::Gone) => {
                let text = format!("{} does not have an image of type Chapter", item.names.name);
                return user_checks::status_text(negotiation, StatusCode::NOT_FOUND, &text);
            }
            Err(error) => return Err(ApiError::Internal(error.to_string())),
        }
    };
    let copy = LocalCopy { path, size: None };
    send_image(state, call, copy, Some(image.date_modified)).await
}

/// What an image response depends on beyond the file.
pub struct ImageCallRef<'a> {
    pub headers: &'a HeaderMap,
    pub params: &'a QueryParams,
    pub request: &'a ImageRequest,
    /// The DLNA headers item and user images get (not the splashscreen).
    pub dlna_headers: bool,
}

impl ImageCall {
    fn as_request(&self) -> ImageCallRef<'_> {
        ImageCallRef {
            headers: &self.headers,
            params: &self.params,
            request: &self.request,
            dlna_headers: true,
        }
    }
}

/// Processes `copy` (written at `modified`) as `call` asks and sends it
/// (`GetImageResult`).
///
/// # Errors
/// The file to send cannot be read (404).
pub async fn send_image(
    state: &AppState,
    call: &ImageCallRef<'_>,
    copy: LocalCopy,
    modified: Option<DateTime<Utc>>,
) -> Result<Response, ApiError> {
    let formats = image_request::output_formats(call.request.format, call.headers, call.params);
    let options = call.request.processing_options(formats);
    let source = ImageSource {
        path: copy.path.clone(),
        date_ticks: modified.map_or(0, foxden_core::dotnet_date::ticks),
        size: copy.size,
    };
    let source_ticks = source.date_ticks;
    let processed = state.images.process(source, options).await;
    let (content_type, path, modified, tag_source) = match processed {
        // An image path can come from an NFO in a library, naming any
        // file; one that is not an image is never sent.
        ProcessedImage::Original if !mime_type(&copy.path).starts_with("image/") => {
            return Err(ApiError::Status(StatusCode::NOT_FOUND));
        }
        ProcessedImage::Original => (
            original_type(&copy.path),
            copy.path,
            Some(modified.unwrap_or_else(foxden_core::dotnet_date::min_value)),
            TagSource::File,
        ),
        // An encoded file is dated by its original (its own time moves
        // when the cache marks it used), or by itself for an undated one.
        ProcessedImage::Encoded { path, format } => (
            format.mime_type(),
            path,
            modified,
            TagSource::Cached { source_ticks },
        ),
    };
    let body = if is_conditional(call.headers) {
        BodyRead::Later
    } else {
        BodyRead::Now
    };
    let read_path = path.clone();
    let opened = tokio::task::spawn_blocking(move || OpenedFile::open(&read_path, body))
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    let Ok(opened) = opened else {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    };
    let file = ServedFile {
        modified: modified
            .unwrap_or_else(|| opened.written.map_or_else(Utc::now, DateTime::<Utc>::from)),
        content_type,
        path,
        tag_source,
        opened,
    };
    respond(call, file)
}

/// An original's type: its file's, but never one a browser would open
/// as a page of the server's origin (an SVG may hold scripts).
fn original_type(path: &Path) -> &'static str {
    match mime_type(path) {
        "image/svg+xml" => "application/octet-stream",
        image => image,
    }
}

/// What a file's entity tag is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagSource {
    /// An original: its path, size and modification time.
    File,
    /// A processed copy: its cache file's path, which the request and the
    /// original's path and date name, and the original's date. Not the
    /// cache file's own time, which moves when the cache marks it used.
    Cached { source_ticks: i64 },
}

/// The image's file on this machine.
pub struct LocalCopy {
    pub path: PathBuf,
    pub size: Option<ImageSize>,
}

/// The image's file: its own path, or for an NFO URL the cached copy,
/// fetched now when missing (`ConvertImageToLocal`). A fetched image's
/// size and blurhash are stored; an image gone from every URL is removed
/// from the item (`None`).
async fn local_copy(
    state: &AppState,
    item: &Item,
    image: &ItemImage,
) -> Result<Option<LocalCopy>, ApiError> {
    let known_size = (image.width > 0 && image.height > 0).then(|| ImageSize {
        width: u32::try_from(image.width).unwrap_or(0),
        height: u32::try_from(image.height).unwrap_or(0),
    });
    if Path::new(&image.path).is_absolute() {
        return Ok(Some(LocalCopy {
            path: PathBuf::from(&image.path),
            size: known_size,
        }));
    }
    if let Some(path) = state.remote_images.cached(&image.path) {
        return Ok(Some(LocalCopy {
            path,
            size: known_size,
        }));
    }
    let mut updated = item.clone();
    let position = updated.images.iter().position(|known| known == image);
    let found = match fetch_remote(state, item, &image.path).await {
        Ok(fetched) => fetched,
        Err(FetchError::Gone) => {
            tracing::info!(url = %image.path, "NFO image gone; removed from the item");
            if let Some(position) = position {
                updated.images.remove(position);
                state.database.items().save_images(&updated).await?;
            }
            return Ok(None);
        }
        Err(FetchError::Failed(error)) => return Err(ApiError::Internal(error)),
    };
    let size = found.facts.as_ref().map(|facts| ImageSize {
        width: facts.width,
        height: facts.height,
    });
    if let (Some(position), Some(facts)) = (position, found.facts) {
        let stored = &mut updated.images[position];
        stored.width = i32::try_from(facts.width).unwrap_or(0);
        stored.height = i32::try_from(facts.height).unwrap_or(0);
        stored.blurhash = Some(facts.blurhash);
        state.database.items().save_images(&updated).await?;
    }
    Ok(Some(LocalCopy {
        path: found.path,
        size,
    }))
}

/// The file sent for a request.
struct ServedFile {
    path: PathBuf,
    content_type: &'static str,
    modified: DateTime<Utc>,
    tag_source: TagSource,
    opened: OpenedFile,
}

/// Files up to this size are read whole on the one trip to the blocking
/// pool that opens them: thumbnails and posters, most of a library
/// grid's 50 to 100 requests at once. Larger ones (fanart, photos) are
/// streamed, not held whole in memory per request.
const WHOLE_FILE_BYTES: u64 = 1024 * 1024;

/// The most a streamed image reads at a time (as `file_response`'s
/// files); never more than the file.
const STREAM_CHUNK_BYTES: u64 = 256 * 1024;

/// When to read a small file's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyRead {
    /// On opening it.
    Now,
    /// Only once it is sent: a conditional request may be answered 304.
    Later,
}

/// An image file opened and stated once: its size, time and content.
struct OpenedFile {
    length: u64,
    /// Its modification time, when the file system keeps one.
    written: Option<SystemTime>,
    content: FileContent,
}

enum FileContent {
    Read(Vec<u8>),
    Open(std::fs::File),
}

impl OpenedFile {
    /// Opens and stats `path`, reading a small file whole when `body`
    /// says now (blocking).
    fn open(path: &Path, body: BodyRead) -> std::io::Result<Self> {
        use std::io::Read;
        let mut file = std::fs::File::open(path)?;
        let metadata = file.metadata()?;
        let length = metadata.len();
        let content = if body == BodyRead::Now && length <= WHOLE_FILE_BYTES {
            let mut bytes = Vec::with_capacity(usize::try_from(length).unwrap_or(0));
            file.read_to_end(&mut bytes)?;
            FileContent::Read(bytes)
        } else {
            FileContent::Open(file)
        };
        Ok(Self {
            length,
            written: metadata.modified().ok(),
            content,
        })
    }

    /// The response body and its length.
    fn into_body(self) -> (axum::body::Body, u64) {
        match self.content {
            FileContent::Read(bytes) => {
                let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                (axum::body::Body::from(bytes), length)
            }
            FileContent::Open(file) => {
                let chunk = usize::try_from(self.length.clamp(1, STREAM_CHUNK_BYTES))
                    .expect("a chunk is at most 256 KiB");
                let reader = tokio::fs::File::from_std(file);
                let stream = tokio_util::io::ReaderStream::with_capacity(reader, chunk);
                (axum::body::Body::from_stream(stream), self.length)
            }
        }
    }
}

/// Whether the request may be answered 304 (`If-None-Match` or
/// `If-Modified-Since` sent).
fn is_conditional(request: &HeaderMap) -> bool {
    request.contains_key(header::IF_NONE_MATCH) || request.contains_key(header::IF_MODIFIED_SINCE)
}

/// `MimeTypes.GetMimeType` for image files.
fn mime_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" | "tbn" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" | "svgz" => "image/svg+xml",
        "ico" => "image/vnd.microsoft.icon",
        "tif" | "tiff" => "image/tiff",
        "jxl" => "image/jxl",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}

/// The year a tagged image may be cached (`cacheDuration`).
const TAGGED_CACHE_SECONDS: i64 = 365 * 24 * 60 * 60;

/// `GetImageResult`: Jellyfin's headers, a 304 in its narrow case, then
/// the file.
fn respond(call: &ImageCallRef<'_>, file: ServedFile) -> Result<Response, ApiError> {
    let now = Utc::now();
    let mut builder = Response::builder();
    if call.dlna_headers {
        builder = builder
            .header("transferMode.dlna.org", "Interactive")
            .header("realTimeInfo.dlna.org", "DLNA.ORG_TLAG=*");
    }
    builder = builder
        .header(header::CONTENT_TYPE, file.content_type)
        .header(header::AGE, (now - file.modified).num_seconds().to_string())
        .header(header::VARY, "Accept")
        .header(header::CONTENT_DISPOSITION, "attachment");
    let caching = caching(call, &file, now);
    let entity_tag = if caching.cacheable {
        entity_tag(&file)
    } else {
        None
    };
    for (name, value) in caching.headers {
        builder = builder.header(name, value);
    }
    if let Some(tag) = &entity_tag {
        builder = builder.header(header::ETAG, tag);
    }
    // If-None-Match, when sent, decides alone (RFC 9110 13.2.2).
    let not_modified = if call.headers.contains_key(header::IF_NONE_MATCH) {
        entity_tag
            .as_deref()
            .is_some_and(|tag| is_none_match_hit(call.headers, tag))
    } else {
        caching.not_modified
    };
    if not_modified {
        return inert(builder.status(StatusCode::NOT_MODIFIED), Body::empty());
    }
    let (body, length) = file.opened.into_body();
    // axum drops the body of a `HEAD` response, keeping the length.
    builder = builder.header(header::CONTENT_LENGTH, length);
    inert(builder, body)
}

/// The response `builder` makes with `body`, inert as every answer of
/// file bytes is (`file_response::make_inert`): an image path may name
/// any file a library or NFO names.
fn inert(builder: Builder, body: Body) -> Result<Response, ApiError> {
    let mut response = builder
        .body(body)
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    file_response::make_inert(response.headers_mut());
    Ok(response)
}

/// The caching headers, and whether to answer 304.
struct Caching {
    headers: Vec<(header::HeaderName, String)>,
    not_modified: bool,
    /// Caching allowed (the client did not ask `no-cache`).
    cacheable: bool,
}

/// `no-cache` asked: nothing cached; else public (a year with a tag),
/// `Last-Modified`, and 304 only when Jellyfin's condition holds: not
/// modified since, and the client's date more than a year old.
fn caching(call: &ImageCallRef<'_>, file: &ServedFile, now: DateTime<Utc>) -> Caching {
    let no_cache = call
        .headers
        .get_all(header::CACHE_CONTROL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| value.contains("no-cache"));
    if no_cache {
        let value = "no-cache, no-store, must-revalidate".to_owned();
        return Caching {
            headers: vec![
                (header::CACHE_CONTROL, value.clone()),
                (header::PRAGMA, value),
            ],
            not_modified: false,
            cacheable: false,
        };
    }
    let tagged = call.request.is_tagged();
    let cache_control = if tagged {
        format!("public, max-age={TAGGED_CACHE_SECONDS}")
    } else {
        "public".to_owned()
    };
    let last_modified = file
        .modified
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    let since = call
        .headers
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| DateTime::parse_from_rfc2822(value).ok())
        .map_or(DateTime::<Utc>::MIN_UTC, |date| date.with_timezone(&Utc));
    let year = chrono::Duration::seconds(TAGGED_CACHE_SECONDS);
    Caching {
        headers: vec![
            (header::CACHE_CONTROL, cache_control),
            (header::LAST_MODIFIED, last_modified),
        ],
        not_modified: tagged && file.modified <= since && since + year < now,
        cacheable: true,
    }
}

/// An entity tag for the file sent (an extension: Jellyfin sends none):
/// an original's from its path, size and modification time, a processed
/// copy's from its cache path and the original's date (`TagSource`).
/// Weak: two encodings of one picture are different files with different
/// tags anyway, and weak tags are all `If-None-Match` compares.
fn entity_tag(file: &ServedFile) -> Option<String> {
    use std::hash::Hash;
    use std::hash::Hasher;
    let mut hasher = DefaultHasher::new();
    file.path.hash(&mut hasher);
    match file.tag_source {
        TagSource::File => {
            let modified = file
                .opened
                .written?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            file.opened.length.hash(&mut hasher);
            modified.hash(&mut hasher);
        }
        TagSource::Cached { source_ticks } => source_ticks.hash(&mut hasher),
    }
    Some(format!("W/\"{:016x}\"", hasher.finish()))
}

/// Whether `If-None-Match` names `tag` (weak comparison, RFC 9110
/// 13.1.2), or is `*`. Requests without it, all of Jellyfin's clients'
/// own, are answered as Jellyfin does.
fn is_none_match_hit(request: &HeaderMap, tag: &str) -> bool {
    let wanted = without_weakness(tag);
    request
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| value.trim() == "*" || quoted_tags(value).any(|sent| sent == wanted))
}

/// An entity tag without its `W/`, quotes kept.
fn without_weakness(tag: &str) -> &str {
    tag.strip_prefix("W/").unwrap_or(tag)
}

/// The quoted tags of an `If-None-Match` list, each without its `W/`. A
/// comma may stand inside quotes, so the list is read by its quotes.
fn quoted_tags(list: &str) -> impl Iterator<Item = &str> {
    let mut rest = list;
    std::iter::from_fn(move || {
        let start = rest.find('"')?;
        let end = start + 1 + rest[start + 1..].find('"')?;
        let tag = &rest[start..=end];
        rest = &rest[end + 1..];
        Some(tag)
    })
}

/// Fetches `urls`, an image of `item` by address: a remote item's come
/// from rustpiped, which the administrator set up and may be on the
/// LAN, and only from its own address (ADR 0010); others are from the
/// media's files, public addresses only.
async fn fetch_remote(
    state: &AppState,
    item: &Item,
    urls: &str,
) -> Result<FetchedImage, FetchError> {
    let remote = item
        .path
        .as_deref()
        .is_some_and(remote_paths::is_remote_path);
    if !remote {
        return state.remote_images.fetch(urls).await;
    }
    match rustpiped_routes::origin(state) {
        Some(origin) => state.remote_images.fetch_from(urls, &origin).await,
        None => Err(FetchError::Failed("no rustpiped address is set".to_owned())),
    }
}
