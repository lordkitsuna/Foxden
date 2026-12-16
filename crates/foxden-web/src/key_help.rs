//! `KeyHelp`: the keyboard shortcuts, listed in a popover every page has
//! (`?`, or the user menu, opens it; `navigation.js` handles the key).
//! The player's keys are `player_keys`' (ADR 0034's P15.11c note).

use leptos::prelude::*;

use crate::translations::Translations;

/// The shortcuts: keys as shown, and what they do.
const SHORTCUTS: [(&str, &str); 19] = [
    ("Space, K", "FoxdenKeyPlayPause"),
    ("←, J", "FoxdenKeyBack"),
    ("→, L", "FoxdenKeyForward"),
    ("↑, ↓", "FoxdenKeyVolume"),
    ("0 – 9", "FoxdenKeyJump"),
    ("Home, End", "FoxdenKeyStartEnd"),
    ("Page Up, Page Down", "FoxdenKeyChapters"),
    ("<, >", "FoxdenKeySpeed"),
    (", .", "FoxdenKeyFrames"),
    ("C", "FoxdenKeySubtitleTrack"),
    ("A", "FoxdenKeyAudioTrack"),
    ("G, H", "FoxdenKeySubtitleSync"),
    ("F", "FoxdenKeyFullscreen"),
    ("M", "FoxdenKeyMute"),
    ("Shift + N", "FoxdenKeyNextEpisode"),
    ("Esc", "FoxdenKeyLeave"),
    ("/, S", "FoxdenKeySearch"),
    ("⌂", "FoxdenKeyHome"),
    ("?", "FoxdenKeyHelp"),
];

/// The popover.
#[component]
pub fn KeyHelp() -> impl IntoView {
    let text = expect_context::<Translations>();
    let rows = SHORTCUTS
        .iter()
        .map(|(keys, what)| {
            view! {
                <dt><kbd>{*keys}</kbd></dt>
                <dd>{text.get(what)}</dd>
            }
        })
        .collect_view();
    view! {
        <div id="key-help" class="menu key-help" popover="auto">
            <p class="menu-title">{text.get("FoxdenKeysTitle")}</p>
            <dl>{rows}</dl>
        </div>
    }
}
