//! Postgres via sqlx: migrations and repositories (L2).
//!
//! Targets PostgreSQL 19. The schema lives in `migrations/` and is embedded
//! into the binary; [`Database::connect`] applies pending migrations.

mod api_key_repository;
mod database;
mod device_listing;
mod device_repository;
mod error;
mod item_ancestors;
mod item_columns;
mod item_lists;
mod item_query;
mod item_repository;
mod item_row;
mod item_side_rows;
mod library_repository;
mod token_hash;
mod user_access_row;
mod user_details;
mod user_repository;
mod user_updates;

pub use api_key_repository::ApiKeyRecord;
pub use api_key_repository::ApiKeyRepository;
pub use database::Database;
pub use database::MIGRATOR;
pub use database::PoolOptions;
pub use device_listing::DeviceListing;
pub use device_listing::DeviceOptionsRecord;
pub use device_repository::DeviceRecord;
pub use device_repository::DeviceRepository;
pub use device_repository::NewDevice;
pub use error::Error;
pub use item_ancestors::ItemAncestors;
pub use item_query::ItemPage;
pub use item_query::ItemQuery;
pub use item_query::ItemSortField;
pub use item_query::ParentFilter;
pub use item_query::SortDirection;
pub use item_query::SortSpec;
pub use item_query::TotalCount;
pub use item_repository::ItemRepository;
pub use library_repository::LibraryRepository;
pub use library_repository::RenameOutcome;
pub use token_hash::token_hash;
pub use user_details::StoredAccessSchedule;
pub use user_details::UserDetails;
pub use user_repository::NewUser;
pub use user_repository::UserName;
pub use user_repository::UserRepository;
pub use user_updates::ConfigurationUpdate;
pub use user_updates::PolicyUpdate;
pub use user_updates::PreferenceValues;
pub use user_updates::UserCounts;
