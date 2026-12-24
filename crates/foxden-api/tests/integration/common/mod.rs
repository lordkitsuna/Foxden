//! Shared fixture for the item route tests: a root, a user root, the
//! libraries "Movies" and "Kids", an administrator, a user limited to
//! Kids and an API key.

#![allow(dead_code, reason = "not every helper is used by the tests")]

mod fixture;
mod media_files;
pub mod query_counter;
mod requests;

#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::Fixture;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::SERVER_ID;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::add_library;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::add_show;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::add_user;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::fixture;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::fixture_with_gpu_and_ffmpeg;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::fixture_with_gpu_only;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::fixture_with_real_ffmpeg;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::fixture_without_ffmpeg;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::item;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::real_ffmpeg;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::save_tree;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::save_under;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use fixture::with_ffmpeg_found;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use media_files::make_coded_source;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use media_files::make_episode_audio;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use media_files::make_source;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use media_files::store_as_heat;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use requests::get;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use requests::list;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use requests::names;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use requests::post;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use requests::send;
#[allow(unused_imports, reason = "each test binary uses a subset")]
pub use requests::user_data;
