//! Metadata refresh pipeline, MetadataProvider trait, editor overrides (L3).

mod metadata_providers;
mod remote_image_fetcher;

pub use metadata_providers::ExternalId;
pub use metadata_providers::MetadataProviders;
pub use remote_image_fetcher::FetchError;
pub use remote_image_fetcher::FetchedImage;
pub use remote_image_fetcher::RemoteImageFetcher;
