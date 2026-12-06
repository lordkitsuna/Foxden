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
    /// ADR 0019: playback decisions are stored for the dashboard
    /// (`/rs/Playback/Decisions`).
    pub decision_records: bool,
}

impl Default for ExtensionOptions {
    fn default() -> Self {
        Self {
            stereo_downmix: true,
            decision_records: true,
        }
    }
}
