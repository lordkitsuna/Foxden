//! `ItemSections`: what an item's page lists below its details, loaded in
//! parallel with jellyfin-web's queries: special features
//! (`renderSpecials`, only when the item has some) and more like this
//! (`renderSimilarItems`, for the kinds it shows them for).

use jf_model::generated::enums::BaseItemKind;
use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemDtoQueryResult;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;

/// The number of similar items jellyfin-web asks for.
const SIMILAR_LIMIT: u32 = 12;

/// The lists below one item's details.
#[derive(Debug, Clone, Default)]
pub struct ItemSections {
    pub special_features: Vec<BaseItemDto>,
    pub similar: Vec<BaseItemDto>,
}

impl ItemSections {
    /// Loads the lists `item` has.
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        item: &BaseItemDto,
    ) -> Result<Self, ApiFailure> {
        let id = item.id;
        let specials = async {
            if item.special_feature_count.unwrap_or(0) > 0 {
                api.get::<Vec<BaseItemDto>>(caller, &format!("/Items/{id}/SpecialFeatures"))
                    .await
            } else {
                Ok(Vec::new())
            }
        };
        let similar = async {
            if shows_similar(item.r#type) {
                let path = format!(
                    "/Items/{id}/Similar?limit={SIMILAR_LIMIT}&fields=PrimaryImageAspectRatio,CanDelete"
                );
                api.get::<BaseItemDtoQueryResult>(caller, &path)
                    .await
                    .map(|result| result.items)
            } else {
                Ok(Vec::new())
            }
        };
        let (special_features, similar) = futures_util::join!(specials, similar);
        Ok(Self {
            special_features: special_features?,
            similar: similar?,
        })
    }
}

/// The kinds jellyfin-web lists similar items for.
fn shows_similar(kind: BaseItemKind) -> bool {
    matches!(
        kind,
        BaseItemKind::Movie
            | BaseItemKind::Trailer
            | BaseItemKind::Series
            | BaseItemKind::Program
            | BaseItemKind::Recording
            | BaseItemKind::MusicAlbum
            | BaseItemKind::MusicArtist
            | BaseItemKind::Playlist
            | BaseItemKind::Audio
    )
}
