//! `AppShell`: the frame around every signed-in page: the top bar with
//! the drawer button, logo and user menu, and the library drawer (a
//! popover on narrow screens, a sidebar on wide ones; no script needed).

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::asset;
use crate::icon::Icon;
use crate::icon::IconName;
use crate::item_menu::ItemMenu;
use crate::item_menu::MenuRights;
use crate::key_help::KeyHelp;
use crate::music_player::MusicPlayer;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::sync_play_bar::SyncPlayBar;
use crate::translations::Translations;

/// The frame, with the page in `children`.
#[component]
pub fn AppShell(shell: ShellData, children: Children) -> impl IntoView {
    let text = expect_context::<Translations>();
    let initial = shell
        .user_name
        .chars()
        .next()
        .map(String::from)
        .unwrap_or_default();
    // The user's image, else their initial.
    let avatar = match &shell.image_tag {
        Some(tag) => {
            let src = format!("UserImage?userId={}&tag={tag}", shell.user_id);
            view! { <img src=src alt=""/> }.into_any()
        }
        None => initial.into_any(),
    };
    let music = shell.music.clone();
    let sync_play = shell.sync_play.clone();
    let user_id = shell.user_id.clone();
    let rights = MenuRights {
        collections: shell.manages_collections,
        delete: shell.deletes_content,
        refresh: shell.is_administrator,
    };
    provide_context(rights);
    view! {
        <header class="topbar">
            <button class="icon-button drawer-toggle" popovertarget="drawer" aria-label=text.get("HeaderLibraries")>
                <Icon name=IconName::Menu/>
            </button>
            <a class="brand" href="web/">
                <img src=asset::LOGO.href() alt=""/>
                <span>"Foxden"</span>
            </a>
            <span class="spacer"></span>
            <a class="icon-button" href="web/syncplay" aria-label=text.get("ButtonSyncPlay") title=text.get("ButtonSyncPlay")>
                <Icon name=IconName::Group/>
            </a>
            <a class="icon-button" href="web/search" aria-label=text.get("Search")>
                <Icon name=IconName::Search/>
            </a>
            <button class="avatar" popovertarget="user-menu" aria-label=text.get("HeaderUser")>{avatar}</button>
            <UserMenu name=shell.user_name/>
        </header>
        <Drawer views=shell.views section=shell.section is_administrator=shell.is_administrator/>
        // The user, for the settings the page script reads from the
        // browser's storage (the screensaver's).
        <main id="content" class="content" data-user=user_id>{children()}</main>
        <div id="player-hold" hidden></div>
        <div id="sync-play-bar">{sync_play.map(|target| view! { <SyncPlayBar target=target/> })}</div>
        <div id="music-bar">{music.map(|target| view! { <MusicPlayer target=target/> })}</div>
        <KeyHelp/>
        <ItemMenu rights=rights/>
    }
}

/// The frame of a guest's pages (P21.5): the logo, leading back to the
/// group's page, and the same slots as `AppShell` (the page swapper and
/// the islands keep working), without libraries or a user menu.
#[component]
pub fn GuestShell(shell: ShellData, children: Children) -> impl IntoView {
    let ShellData {
        music, sync_play, ..
    } = shell;
    view! {
        <header class="topbar">
            <a class="brand" href="web/guest/watch">
                <img src=asset::LOGO.href() alt=""/>
                <span>"Foxden"</span>
            </a>
        </header>
        <main id="content" class="content">{children()}</main>
        <div id="player-hold" hidden></div>
        <div id="sync-play-bar">{sync_play.map(|target| view! { <SyncPlayBar target=target/> })}</div>
        <div id="music-bar">{music.map(|target| view! { <MusicPlayer target=target/> })}</div>
        <KeyHelp/>
    }
}

/// The drawer: home, favourites, the libraries and, for
/// administrators, the dashboard.
#[component]
fn Drawer(views: Vec<BaseItemDto>, section: Section, is_administrator: bool) -> impl IntoView {
    let text = expect_context::<Translations>();
    let current = |wanted: &Section| (section == *wanted).then_some("page");
    let home_current = current(&Section::Home);
    let favorites_current = current(&Section::Favorites);
    let dashboard_current = current(&Section::Dashboard);
    let entries = views
        .into_iter()
        .map(|view| {
            let is_current = section == Section::Library(view.id.to_string());
            let aria_current = is_current.then_some("page");
            view! { <DrawerEntry view=view aria_current=aria_current/> }
        })
        .collect_view();
    let administration = is_administrator.then(|| {
        view! {
            <p class="nav-heading">{text.get("HeaderAdmin")}</p>
            <a class="nav-item" href="web/dashboard" aria-current=dashboard_current>
                <Icon name=IconName::Dashboard/>
                {text.get("TabDashboard")}
            </a>
        }
    });
    view! {
        <nav id="drawer" class="drawer" popover="auto" aria-label=text.get("HeaderLibraries")>
            <a class="nav-item" href="web/" aria-current=home_current>
                <Icon name=IconName::Home/>
                {text.get("Home")}
            </a>
            <a class="nav-item" href="web/favorites" aria-current=favorites_current>
                <Icon name=IconName::Heart/>
                {text.get("Favorites")}
            </a>
            <p class="nav-heading">{text.get("HeaderLibraries")}</p>
            {entries}
            {administration}
        </nav>
    }
}

/// The user's menu: settings, the shortcut list, the About page, the
/// app's server list (in the Jellyfin apps' shell only), signing out.
#[component]
fn UserMenu(name: String) -> impl IntoView {
    let text = expect_context::<Translations>();
    view! {
    <div id="user-menu" class="menu" popover="auto">
        <p class="menu-title">{name}</p>
        <a class="menu-item" href="web/settings/display">{text.get("Settings")}</a>
        <button class="menu-item" type="button" popovertarget="key-help">{text.get("FoxdenKeysTitle")}</button>
        <a class="menu-item" href="web/about">{text.get("FoxdenAbout")}</a>
        <button class="menu-item" type="button" data-select-server hidden>{text.get("SelectServer")}</button>
        <form method="post" action="web/logout" data-reload="">
            <button class="menu-item" type="submit">
                <Icon name=IconName::SignOut/>
                {text.get("ButtonSignOut")}
            </button>
        </form>
    </div>
    }
}

/// One library in the drawer.
#[component]
fn DrawerEntry(view: BaseItemDto, aria_current: Option<&'static str>) -> impl IntoView {
    let href = format!("web/library/{}", view.id);
    let icon = IconName::for_collection(view.collection_type);
    view! {
        <a class="nav-item" href=href aria-current=aria_current>
            <Icon name=icon/>
            {view.name.unwrap_or_default()}
        </a>
    }
}
