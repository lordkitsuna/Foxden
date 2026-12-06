//! Image processing and cache, replaces Jellyfin.Drawing.Skia (L1).

pub mod blurhash;
mod image_facts;
mod image_processor;
mod image_size;
mod output_format;
mod overlay;
mod processing_options;
mod webp_encoder;

pub use image_facts::ImageFacts;
pub use image_facts::ImageReadError;
pub use image_processor::ImageProcessor;
pub use image_processor::OriginalImage;
pub use image_processor::ProcessError;
pub use image_processor::ProcessedImage;
pub use image_size::ImageSize;
pub use image_size::SizeRequest;
pub use output_format::OutputFormat;
pub use output_format::may_be_transparent;
pub use overlay::ColorError;
pub use overlay::Overlays;
pub use processing_options::ProcessingOptions;
