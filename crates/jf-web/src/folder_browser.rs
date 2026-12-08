//! `FolderBrowser`: the server's folders, for choosing a library folder
//! without script (jellyfin-web's directory browser): the folders of the
//! path asked (`/Environment/DirectoryContents`), or the drives
//! (`/Environment/Drives`), each a link to its own listing, with the
//! parent above them. The page building it says where links go.

use jf_model::generated::objects::FileSystemEntryInfo;
use leptos::prelude::*;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::translations::Translations;

/// The folders shown.
#[derive(Debug, Clone, Default)]
pub struct FolderListing {
    /// The folder listed; empty for the drives.
    pub path: String,
    pub parent: Option<String>,
    pub folders: Vec<FileSystemEntryInfo>,
}

impl FolderListing {
    /// The folders in `path`, or the drives when it is empty. A folder
    /// that cannot be listed shows the drives.
    pub async fn load(api: &ApiClient, caller: &Caller, path: &str) -> Result<Self, ApiFailure> {
        let path = path.trim();
        if !path.is_empty() {
            let encoded: String = form_urlencoded::byte_serialize(path.as_bytes()).collect();
            let listed = api
                .get::<Vec<FileSystemEntryInfo>>(
                    caller,
                    &format!("/Environment/DirectoryContents?path={encoded}&includeDirectories=true&includeFiles=false"),
                )
                .await;
            if let Ok(folders) = listed {
                return Ok(Self {
                    path: path.to_owned(),
                    parent: parent_of(path),
                    folders,
                });
            }
        }
        let drives: Vec<FileSystemEntryInfo> = api.get(caller, "/Environment/Drives").await?;
        Ok(Self {
            path: String::new(),
            parent: None,
            folders: drives,
        })
    }
}

/// The folder above `path`, none at the top.
fn parent_of(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let cut = trimmed.rfind(['/', '\\'])?;
    let parent = &trimmed[..cut];
    Some(if parent.is_empty() {
        "/".to_owned()
    } else {
        parent.to_owned()
    })
}

/// The listing; each folder links to `link_to` with `path=` added.
#[component]
pub fn FolderBrowser(listing: FolderListing, link_to: String) -> impl IntoView {
    let text = expect_context::<Translations>();
    let href = move |path: &str| {
        let encoded: String = form_urlencoded::byte_serialize(path.as_bytes()).collect();
        format!("{link_to}&path={encoded}")
    };
    let parent = listing
        .parent
        .as_deref()
        .map(|parent| view! { <li><a href=href(parent)>".."</a></li> });
    let folders = listing
        .folders
        .iter()
        .map(|folder| view! { <li><a href=href(&folder.path)>{folder.name.clone()}</a></li> })
        .collect_view();
    view! {
        <div class="folder-browser">
            <p class="settings-hint">{text.get("HeaderSelectPath")}" "<code>{listing.path.clone()}</code></p>
            <ul>{parent}{folders}</ul>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parents_climb_to_the_root() {
        assert_eq!(parent_of("/media/movies/").as_deref(), Some("/media"));
        assert_eq!(parent_of("/media").as_deref(), Some("/"));
        assert_eq!(parent_of("/"), None);
        assert_eq!(parent_of(r"C:\Media").as_deref(), Some("C:"));
    }
}
