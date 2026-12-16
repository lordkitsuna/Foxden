//! `LibraryScans`: the libraries being scanned, with their progress, at
//! the top of the home page for administrators (a new server's home is
//! otherwise empty until the first scan finds something). The bars move
//! with the server's `RefreshProgress` messages (navigation.js), which
//! only administrators' sessions receive, as in Jellyfin.

use foxden_model::generated::objects::VirtualFolderInfo;
use leptos::prelude::*;

use crate::api_client::ApiClient;
use crate::caller::Caller;
use crate::translations::Translations;

/// A library being scanned.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanningLibrary {
    pub name: String,
    /// Its id as `RefreshProgress` gives it: 32 hex digits.
    pub item_id: String,
    /// Percent.
    pub progress: f64,
}

/// The libraries `caller` may see being scanned: none for other users.
pub async fn load(
    api: &ApiClient,
    caller: &Caller,
    is_administrator: bool,
) -> Vec<ScanningLibrary> {
    if !is_administrator {
        return Vec::new();
    }
    let Ok(libraries) = api
        .get::<Vec<VirtualFolderInfo>>(caller, "/Library/VirtualFolders")
        .await
    else {
        return Vec::new();
    };
    scanning(libraries)
}

/// The libraries whose refresh is active.
fn scanning(libraries: Vec<VirtualFolderInfo>) -> Vec<ScanningLibrary> {
    let mut scans = Vec::new();
    for library in libraries {
        if library.refresh_status.as_deref() != Some("Active") {
            continue;
        }
        let Some(item_id) = library.item_id else {
            continue;
        };
        scans.push(ScanningLibrary {
            name: library.name.unwrap_or_default(),
            item_id: item_id.replace('-', "").to_ascii_lowercase(),
            progress: library.refresh_progress.unwrap_or(0.0),
        });
    }
    scans
}

/// The scans, each with its bar; nothing when none runs.
#[component]
pub fn LibraryScans(scans: Vec<ScanningLibrary>) -> impl IntoView {
    let text = expect_context::<Translations>();
    if scans.is_empty() {
        return None;
    }
    let rows = scans
        .into_iter()
        .map(|scan| {
            let title = text.get("FoxdenScanningLibrary").replace("{0}", &scan.name);
            view! {
                <div class="home-scan">
                    <strong>{title}</strong>
                    <progress max="100" value=scan.progress data-scan-item=scan.item_id></progress>
                </div>
            }
        })
        .collect_view();
    Some(view! {
        <section class="home-scans" aria-live="polite">
            {rows}
            <p class="settings-hint">{text.get("FoxdenScanningLibraryHint")}</p>
        </section>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_active_refreshes_show() {
        let library = |name: &str, status: &str| VirtualFolderInfo {
            name: Some(name.to_owned()),
            item_id: Some("0E8AE77C-3397-864D-D3E7-AB6E4CAA90C8".to_owned()),
            refresh_status: Some(status.to_owned()),
            refresh_progress: Some(42.0),
            ..Default::default()
        };
        let scans = scanning(vec![library("Anime", "Active"), library("Films", "Idle")]);
        assert_eq!(
            scans,
            [ScanningLibrary {
                name: "Anime".to_owned(),
                item_id: "0e8ae77c3397864dd3e7ab6e4caa90c8".to_owned(),
                progress: 42.0,
            }]
        );
    }
}
