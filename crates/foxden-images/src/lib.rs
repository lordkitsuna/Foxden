//! Image processing and cache, replaces Jellyfin.Drawing.Skia (L1).

pub mod blurhash;
mod cache_budget;
mod image_facts;
mod image_processor;
mod image_size;
mod jxl_encoder;
#[cfg(feature = "jxl-libjxl")]
mod libjxl_encoder;
mod output_format;
mod overlay;
mod perspective;
mod processing_options;
pub mod rgb_jpeg;
#[cfg(feature = "jxl-rust")]
mod rust_jxl_encoder;
mod splashscreen_builder;
mod square_collage;
mod tile_sheet;
mod webp_encoder;

pub use cache_budget::CacheBudget;
pub use image_facts::ImageFacts;
pub use image_facts::ImageReadError;
pub use image_processor::ImageProcessor;
pub use image_processor::Lookup;
pub use image_processor::OriginalImage;
pub use image_processor::ProcessError;
pub use image_processor::ProcessedImage;
pub use image_size::ImageSize;
pub use image_size::SizeRequest;
pub use jxl_encoder::JxlBackend;
pub use jxl_encoder::JxlEncoder;
pub use jxl_encoder::JxlError;
pub use jxl_encoder::JxlPixels;
pub use jxl_encoder::distance_from_quality;
pub use jxl_encoder::jxl_backend;
pub use jxl_encoder::jxl_encoder;
pub use output_format::OutputFormat;
pub use output_format::may_be_transparent;
pub use overlay::ColorError;
pub use overlay::Overlays;
pub use processing_options::ProcessingOptions;
pub use splashscreen_builder::SPLASHSCREEN_HEIGHT;
pub use splashscreen_builder::SPLASHSCREEN_ROWS;
pub use splashscreen_builder::SPLASHSCREEN_WIDTH;
pub use splashscreen_builder::SplashscreenBuilder;
pub use splashscreen_builder::SplashscreenError;
pub use square_collage::COLLAGE_SIZE;
pub use square_collage::square_collage;
pub use tile_sheet::TileSheet;
