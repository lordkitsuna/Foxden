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
    Users,
    Libraries,
    Metadata,
}

/// One entry of the section list.
struct Entry {
    page: DashboardPage,
    href: &'static str,
    label: &'static str,
}

const ENTRIES: [Entry; 6] = [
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
