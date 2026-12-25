//! `DashboardFrame`: the administrators' dashboard around its pages: the
//! list of its sections (jellyfin-web's dashboard drawer, the sections
//! we have) beside the page.

use leptos::prelude::*;

use crate::translations::Translations;

/// A dashboard page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashboardPage {
    Home,
    General,
    Networking,
    Branding,
    Users,
    Libraries,
    Metadata,
    LibraryDisplay,
    Subscriptions,
    Denkeeper,
    Resume,
    Streaming,
    StreamLimits,
    Storage,
    Transcoding,
    Trickplay,
    Tasks,
    Activity,
    Logs,
    Devices,
    Keys,
    Webhooks,
    SignIn,
    Plugins,
    Backups,
}

/// One entry of the section list.
struct Entry {
    page: DashboardPage,
    href: &'static str,
    label: &'static str,
}

const ENTRIES: [Entry; 25] = [
    Entry {
        page: DashboardPage::Home,
        href: "web/dashboard",
        label: "TabDashboard",
    },
    Entry {
        page: DashboardPage::General,
        href: "web/dashboard/settings",
        label: "General",
    },
    Entry {
        page: DashboardPage::Networking,
        href: "web/dashboard/networking",
        label: "TabNetworking",
    },
    Entry {
        page: DashboardPage::Branding,
        href: "web/dashboard/branding",
        label: "HeaderBranding",
    },
    Entry {
        page: DashboardPage::Users,
        href: "web/dashboard/users",
        label: "HeaderUsers",
    },
    Entry {
        page: DashboardPage::Libraries,
        href: "web/dashboard/libraries",
        label: "HeaderLibraries",
    },
    Entry {
        page: DashboardPage::Metadata,
        href: "web/dashboard/libraries/metadata",
        label: "LabelMetadata",
    },
    Entry {
        page: DashboardPage::LibraryDisplay,
        href: "web/dashboard/libraries/display",
        label: "Display",
    },
    Entry {
        page: DashboardPage::Subscriptions,
        href: "web/dashboard/subscriptions",
        label: "FoxdenSubscriptions",
    },
    Entry {
        page: DashboardPage::Denkeeper,
        href: "web/dashboard/denkeeper",
        label: "FoxdenDenkeeper",
    },
    Entry {
        page: DashboardPage::Transcoding,
        href: "web/dashboard/playback/transcoding",
        label: "Transcoding",
    },
    Entry {
        page: DashboardPage::Resume,
        href: "web/dashboard/playback/resume",
        label: "ButtonResume",
    },
    Entry {
        page: DashboardPage::Streaming,
        href: "web/dashboard/playback/streaming",
        label: "TabStreaming",
    },
    Entry {
        page: DashboardPage::StreamLimits,
        href: "web/dashboard/playback/streamlimits",
        label: "FoxdenStreamLimits",
    },
    Entry {
        page: DashboardPage::Trickplay,
        href: "web/dashboard/playback/trickplay",
        label: "Trickplay",
    },
    Entry {
        page: DashboardPage::Storage,
        href: "web/dashboard/playback/storage",
        label: "FoxdenStorage",
    },
    Entry {
        page: DashboardPage::Tasks,
        href: "web/dashboard/tasks",
        label: "TabScheduledTasks",
    },
    Entry {
        page: DashboardPage::Activity,
        href: "web/dashboard/activity",
        label: "HeaderActivity",
    },
    Entry {
        page: DashboardPage::Logs,
        href: "web/dashboard/logs",
        label: "TabLogs",
    },
    Entry {
        page: DashboardPage::Devices,
        href: "web/dashboard/devices",
        label: "HeaderDevices",
    },
    Entry {
        page: DashboardPage::Keys,
        href: "web/dashboard/keys",
        label: "HeaderApiKeys",
    },
    Entry {
        page: DashboardPage::Webhooks,
        href: "web/dashboard/webhooks",
        label: "FoxdenWebhooks",
    },
    Entry {
        page: DashboardPage::SignIn,
        href: "web/dashboard/signin",
        label: "FoxdenSignIn",
    },
    Entry {
        page: DashboardPage::Plugins,
        href: "web/dashboard/plugins",
        label: "TabPlugins",
    },
    Entry {
        page: DashboardPage::Backups,
        href: "web/dashboard/backups",
        label: "HeaderBackups",
    },
];

/// The dashboard's frame, `current` marked, the page in `children`.
#[component]
pub fn DashboardFrame(current: DashboardPage, children: Children) -> impl IntoView {
    let text = expect_context::<Translations>();
    let entries = ENTRIES
        .iter()
        .map(|entry| {
            let aria_current = (entry.page == current).then_some("page");
            view! { <a class="dashboard-link" href=entry.href aria-current=aria_current>{text.get(entry.label)}</a> }
        })
        .collect_view();
    view! {
        <div class="dashboard">
            <nav class="dashboard-nav" aria-label=text.get("HeaderAdmin")>{entries}</nav>
            <div class="dashboard-body">{children()}</div>
        </div>
    }
}
