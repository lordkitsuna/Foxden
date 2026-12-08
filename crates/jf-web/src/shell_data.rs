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
    /// The user's libraries (`/UserViews`), in their order.
    pub views: Vec<BaseItemDto>,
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
        Ok(Self {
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
