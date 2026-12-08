//! `ShellData`: what the app shell around every signed-in page shows:
//! the user's name and libraries.

use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use jf_model::generated::objects::UserDto;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;

/// The shell's data.
#[derive(Debug, Clone)]
pub struct ShellData {
    pub user_name: String,
    /// The user's id (32 hex digits), for settings kept per user in the
    /// browser.
    pub user_id: String,
    /// The user's libraries (`/UserViews`), in their order.
    pub views: Vec<BaseItemDto>,
    /// Libraries the user left out of the home page's Latest rows.
    pub latest_excludes: Vec<String>,
    /// Where the page belongs, highlighted in the drawer.
    pub section: Section,
}

/// The drawer entry a page belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    Home,
    /// A library, by id.
    Library(String),
    /// Neither (an item's page).
    Other,
}

impl ShellData {
    /// Loads the user and their libraries.
    pub async fn load(api: &ApiClient, caller: &Caller) -> Result<Self, ApiFailure> {
        let user: UserDto = api.get(caller, "/Users/Me").await?;
        let views: BaseItemDtoQueryResult = api.get(caller, "/UserViews").await?;
        let latest_excludes = user
            .configuration
            .map(|configuration| configuration.latest_items_excludes)
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .collect();
        Ok(Self {
            latest_excludes,
            user_id: user.id.to_string(),
            user_name: user.name.unwrap_or_default(),
            views: views.items,
            section: Section::Home,
        })
    }

    /// The same, belonging to `section`.
    #[must_use]
    pub fn in_section(self, section: Section) -> Self {
        Self { section, ..self }
    }
}
