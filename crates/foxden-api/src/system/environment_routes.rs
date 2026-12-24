//! `EnvironmentController` (`Jellyfin.Api/Controllers/EnvironmentController.cs`):
//! the dashboard's folder browser. All routes need an administrator, or
//! anyone before the startup wizard is done (`FirstTimeSetupOrElevated`).

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_model::generated::enums::FileSystemEntryType;
use foxden_model::generated::objects::DefaultDirectoryBrowserInfoDto;
use foxden_model::generated::objects::FileSystemEntryInfo;
use foxden_model::generated::objects::ValidatePathDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::FirstTimeSetupOrElevated;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::library::media_folders;
use crate::system::drive_type_table;

/// The Environment routes.
pub const ENVIRONMENT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Environment/DefaultDirectoryBrowser",
        endpoint: |filter| routing::on(filter, default_directory_browser),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Environment/DirectoryContents",
        endpoint: |filter| routing::on(filter, directory_contents),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Environment/Drives",
        endpoint: |filter| routing::on(filter, drives),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Environment/NetworkShares",
        endpoint: |filter| routing::on(filter, network_shares),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Environment/ParentPath",
        endpoint: |filter| routing::on(filter, parent_path),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Environment/ValidatePath",
        endpoint: |filter| routing::on(filter, validate_path),
    },
];

/// `GET /Environment/DefaultDirectoryBrowser`: no default folder (`{}`).
async fn default_directory_browser(
    _: Authorized<FirstTimeSetupOrElevated>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&DefaultDirectoryBrowserInfoDto { path: None })
}

/// `GET /Environment/DirectoryContents?path=&includeFiles=&includeDirectories=`:
/// the folder's entries of the kinds asked for (none by default), hidden
/// ones included, sorted by full path. A missing folder is 404, a path
/// that is not a folder 500; an unreadable folder lists nothing
/// (`IgnoreInaccessible`). A bare UNC host (`\\server`) lists nothing.
async fn directory_contents(
    _: Authorized<FirstTimeSetupOrElevated>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let path = query.required("path")?;
    let include_files = query.optional_bool("includeFiles")?.unwrap_or(false);
    let include_directories = query.optional_bool("includeDirectories")?.unwrap_or(false);
    if path.starts_with(r"\\") && path.rfind('\\') == Some(1) {
        return negotiation.json(&Vec::<FileSystemEntryInfo>::new());
    }
    let folder =
        std::path::absolute(path).map_err(|error| ApiError::Internal(error.to_string()))?;
    let mut entries = list_folder(&folder)?;
    entries.retain(|entry| match entry.r#type {
        FileSystemEntryType::Directory => include_directories,
        _ => include_files,
    });
    entries.sort_by(|left, right| culture_order(&left.path, &right.path));
    negotiation.json(&entries)
}

/// The entries of `folder`; a symbolic link is what it points to.
fn list_folder(folder: &Path) -> Result<Vec<FileSystemEntryInfo>, ApiError> {
    let reader = match fs::read_dir(folder) {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(ApiError::Exception(StatusCode::NOT_FOUND));
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Ok(Vec::new()),
        Err(error) => return Err(ApiError::Internal(format!("{}: {error}", folder.display()))),
    };
    let mut entries = Vec::new();
    for entry in reader.flatten() {
        let path = entry.path();
        let is_directory = fs::metadata(&path).is_ok_and(|metadata| metadata.is_dir());
        entries.push(FileSystemEntryInfo {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            r#type: if is_directory {
                FileSystemEntryType::Directory
            } else {
                FileSystemEntryType::File
            },
        });
    }
    Ok(entries)
}

/// `OrderBy` with .NET's culture comparer, approximately: letters compare
/// ignoring case first, then lower case before upper case, then by code
/// point.
fn culture_order(left: &str, right: &str) -> Ordering {
    let folded = |text: &str| text.to_lowercase();
    folded(left)
        .cmp(&folded(right))
        .then_with(|| right.cmp(left))
}

/// `GET /Environment/Drives` (`DriveInfo.GetDrives`): the mount points
/// whose file system .NET calls fixed, network or removable, that exist
/// and have a size, in mount order.
async fn drives(
    _: Authorized<FirstTimeSetupOrElevated>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mut drives: Vec<FileSystemEntryInfo> = Vec::new();
    for line in mounts.lines() {
        let Some(mount_point) = line.split(' ').nth(1).map(unescape_mount_path) else {
            continue;
        };
        if is_listed_drive(Path::new(&mount_point))
            && drives.iter().all(|drive| drive.path != mount_point)
        {
            drives.push(FileSystemEntryInfo {
                name: mount_point.clone(),
                path: mount_point,
                r#type: FileSystemEntryType::Directory,
            });
        }
    }
    negotiation.json(&drives)
}

fn is_listed_drive(mount_point: &Path) -> bool {
    let Ok(stats) = rustix::fs::statfs(mount_point) else {
        return false;
    };
    let magic = u64::try_from(stats.f_type).unwrap_or_default();
    let kind = drive_type_table::drive_type(magic);
    let size = u64::try_from(stats.f_bsize)
        .unwrap_or_default()
        .saturating_mul(stats.f_blocks);
    matches!(kind, "Fixed" | "Network" | "Removable") && size != 0 && mount_point.is_dir()
}

/// A mount table path with its octal escapes (`\040` for a space) undone.
fn unescape_mount_path(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let octal = bytes.get(index + 1..index + 4).filter(|digits| {
            bytes[index] == b'\\' && digits.iter().all(|digit| (b'0'..=b'7').contains(digit))
        });
        if let Some(digits) = octal {
            let value = digits
                .iter()
                .fold(0_u32, |value, digit| value * 8 + u32::from(digit - b'0'));
            out.push(u8::try_from(value).unwrap_or(b'?'));
            index += 4;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `GET /Environment/NetworkShares` (obsolete): always empty.
async fn network_shares(
    _: Authorized<FirstTimeSetupOrElevated>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    tracing::warn!("Obsolete endpoint accessed: /Environment/NetworkShares");
    negotiation.json(&Vec::<FileSystemEntryInfo>::new())
}

/// `GET /Environment/ParentPath?path=`: `Path.GetDirectoryName`, or the
/// part before the last `\` of a UNC path; 204 when there is none.
async fn parent_path(
    _: Authorized<FirstTimeSetupOrElevated>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let path = query.required("path")?;
    let mut parent = directory_name(path);
    if parent.as_deref().is_none_or(str::is_empty)
        && path.starts_with('\\')
        && let Some(index) = path.rfind('\\')
    {
        let unc = &path[..index];
        parent = (!unc.trim_start_matches('\\').trim().is_empty()).then(|| unc.to_owned());
    }
    match parent {
        Some(parent) => negotiation.string(&parent),
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

/// .NET's `Path.GetDirectoryName` on Unix: separators collapsed, the part
/// before the last one with trailing separators trimmed; `None` for an
/// empty path or the root, empty for a bare name.
fn directory_name(path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    let mut normalized = String::with_capacity(path.len());
    for character in path.chars() {
        if !(character == '/' && normalized.ends_with('/')) {
            normalized.push(character);
        }
    }
    let root = usize::from(normalized.starts_with('/'));
    let bytes = normalized.as_bytes();
    let mut end = bytes.len();
    if end <= root {
        return None;
    }
    while end > root {
        end -= 1;
        if bytes[end] == b'/' {
            break;
        }
    }
    while end > root && bytes[end - 1] == b'/' {
        end -= 1;
    }
    Some(normalized[..end].to_owned())
}

/// `POST /Environment/ValidatePath`: 404 unless the path exists as the
/// kind asked for (either kind without `IsFile`); `ValidateWritable`
/// (only without `IsFile`) writes and deletes a probe file in it, a
/// failure being Jellyfin's exception (404 for a missing folder, else
/// 500). A library folder, or one inside it, is not written to and
/// answers as one the server cannot write to (500): the media are the
/// *arr manager's (ADR 0070), and a locked server could not write there
/// anyway.
async fn validate_path(
    _: Authorized<FirstTimeSetupOrElevated>,
    State(state): State<AppState>,
    body: Result<JsonBody<ValidatePathDto>, JsonBodyRejection>,
) -> Result<StatusCode, ApiError> {
    let JsonBody(dto) = body.map_err(|rejection| rejection.for_parameter("validatePathDto"))?;
    let path = dto.path.as_deref().map(PathBuf::from);
    let exists = match (dto.is_file, &path) {
        (_, None) => false,
        (Some(true), Some(path)) => path.is_file(),
        (Some(false), Some(path)) => path.is_dir(),
        (None, Some(path)) => path.exists(),
    };
    if !exists {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    if dto.is_file.is_none()
        && dto.validate_writable
        && let Some(path) = path
    {
        let locations = media_folders::locations(&state).await?;
        if let Some(location) = media_folders::holding(&path, &locations) {
            return Err(ApiError::Internal(format!(
                "{} is in the library folder {location}, which the server only reads",
                path.display()
            )));
        }
        let probe = path.join(Uuid::new_v4().to_string());
        let written = fs::write(&probe, "");
        if probe.exists() {
            let _ = fs::remove_file(&probe);
        }
        written.map_err(|error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
                ApiError::Exception(StatusCode::NOT_FOUND)
            }
            _ => ApiError::Internal(format!("{} is not writable: {error}", path.display())),
        })?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_names_follow_dotnet() {
        for (path, expected) in [
            ("/", None),
            ("", None),
            ("/media", Some("/")),
            ("/media/films", Some("/media")),
            ("/media/films/", Some("/media/films")),
            ("//media//films", Some("/media")),
            ("films", Some("")),
            ("films/new", Some("films")),
        ] {
            assert_eq!(directory_name(path).as_deref(), expected, "{path}");
        }
    }

    #[test]
    fn mount_paths_unescape() {
        assert_eq!(unescape_mount_path(r"/mnt/My\040Films"), "/mnt/My Films");
        assert_eq!(unescape_mount_path(r"/mnt/tab\011x\134y"), "/mnt/tab\tx\\y");
    }

    #[test]
    fn names_sort_ignoring_case_lower_first() {
        let mut names = vec!["/b", "/A", "/a", "/C"];
        names.sort_by(|left, right| culture_order(left, right));
        assert_eq!(names, ["/a", "/A", "/b", "/C"]);
    }
}
