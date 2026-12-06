//! `ExtensionOptions`: the switches for our extensions to Jellyfin's API
//! (ADR 0005), kept in `extensions.toml`. Each defaults to on; a switched
//! off extension's `/rs/` routes answer 404 and plain Jellyfin requests
//! never see a difference either way.

use serde::Deserialize;
use serde::Serialize;

/// Which extensions are on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ExtensionOptions {
    /// ADR 0011: users may have audio mixed to stereo on the server, per
    /// device (`/rs/Playback/StereoDownmix`).
    pub stereo_downmix: bool,
}

impl Default for ExtensionOptions {
    fn default() -> Self {
        Self {
            stereo_downmix: true,
        }
    }
}
