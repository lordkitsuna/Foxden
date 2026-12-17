//! `SettingsNav`: the tabs between the user's settings pages.

use leptos::prelude::*;

use crate::translations::Translations;

/// A settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPage {
    Profile,
    Display,
    Home,
    Playback,
    Subtitles,
    Equalizer,
    SignIn,
    QuickConnect,
    Subscriptions,
}

/// A tab: its page, address and label key.
struct Tab {
    page: SettingsPage,
    href: &'static str,
    label: &'static str,
}

const TABS: [Tab; 9] = [
    Tab {
        page: SettingsPage::Profile,
        href: "web/settings/profile",
        label: "Profile",
    },
    Tab {
        page: SettingsPage::Display,
        href: "web/settings/display",
        label: "Display",
    },
    Tab {
        page: SettingsPage::Home,
        href: "web/settings/home",
        label: "FoxdenHomeScreen",
    },
    Tab {
        page: SettingsPage::Playback,
        href: "web/settings/playback",
        label: "TitlePlayback",
    },
    Tab {
        page: SettingsPage::Subtitles,
        href: "web/settings/subtitles",
        label: "Subtitles",
    },
    Tab {
        page: SettingsPage::Equalizer,
        href: "web/settings/equalizer",
        label: "FoxdenEqualizer",
    },
    Tab {
        page: SettingsPage::SignIn,
        href: "web/settings/sign-in",
        label: "FoxdenSignInTab",
    },
    Tab {
        page: SettingsPage::QuickConnect,
        href: "web/settings/quick-connect",
        label: "QuickConnect",
    },
    Tab {
        page: SettingsPage::Subscriptions,
        href: "web/settings/subscriptions",
        label: "FoxdenSubscriptions",
    },
];

/// The tabs, `current` marked.
#[component]
pub fn SettingsNav(current: SettingsPage) -> impl IntoView {
    let text = expect_context::<Translations>();
    let tabs = TABS
        .iter()
        .map(|tab| {
            let aria_current = (tab.page == current).then_some("page");
            view! { <a class="tab" href=tab.href aria-current=aria_current>{text.get(tab.label)}</a> }
        })
        .collect_view();
    view! { <nav class="tabs settings-tabs" aria-label=text.get("Settings")>{tabs}</nav> }
}
