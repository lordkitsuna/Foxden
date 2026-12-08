//! `KeyHelp`: the keyboard shortcuts, listed in a popover every page has
//! (`?`, or the user menu, opens it; `navigation.js` handles the key).
//! The player's keys are `player_keys`' (ADR 0034's P15.11c note).

use leptos::prelude::*;

use crate::translations::Translations;

/// The shortcuts: keys as shown, and what they do.
const SHORTCUTS: [(&str, &str); 19] = [
    ("Space, K", "RsKeyPlayPause"),
    ("←, J", "RsKeyBack"),
    ("→, L", "RsKeyForward"),
    ("↑, ↓", "RsKeyVolume"),
    ("0 – 9", "RsKeyJump"),
    ("Home, End", "RsKeyStartEnd"),
    ("Page Up, Page Down", "RsKeyChapters"),
    ("<, >", "RsKeySpeed"),
    (", .", "RsKeyFrames"),
    ("C", "RsKeySubtitleTrack"),
    ("A", "RsKeyAudioTrack"),
    ("G, H", "RsKeySubtitleSync"),
    ("F", "RsKeyFullscreen"),
    ("M", "RsKeyMute"),
    ("Shift + N", "RsKeyNextEpisode"),
    ("Esc", "RsKeyLeave"),
    ("/, S", "RsKeySearch"),
    ("⌂", "RsKeyHome"),
    ("?", "RsKeyHelp"),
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
            <p class="menu-title">{text.get("RsKeysTitle")}</p>
            <dl>{rows}</dl>
        </div>
    }
}
