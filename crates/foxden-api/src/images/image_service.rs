//! `ImageService`: item image processing off the async threads, at most
//! `ParallelImageEncodingLimit` at once (Jellyfin's `ImageProcessor`
//! semaphore; 0 means one per processor).

use std::path::Path;
use std::path::PathBuf;

use foxden_images::ImageProcessor;
use foxden_images::ImageSize;
use foxden_images::OriginalImage;
use foxden_images::ProcessedImage;
use foxden_images::ProcessingOptions;
use tokio::sync::Semaphore;

/// The original image of a request, owned for the blocking thread.
#[derive(Debug, Clone)]
pub struct ImageSource {
    pub path: PathBuf,
    pub date_ticks: i64,
    pub size: Option<ImageSize>,
}

/// Processes item images into `<cache>/images`.
#[derive(Debug)]
pub struct ImageService {
    processor: ImageProcessor,
    limit: Semaphore,
}

impl ImageService {
    /// A service caching under `images_folder`, running `limit` encodings
    /// at once (0: one per processor).
    #[must_use]
    pub fn new(images_folder: &Path, limit: i32) -> Self {
        let limit = usize::try_from(limit)
            .ok()
            .filter(|&limit| limit > 0)
            .unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get)
            });
        Self {
            processor: ImageProcessor::new(images_folder),
            limit: Semaphore::new(limit),
        }
    }

    /// The file to send for `source` with `options`.
    pub async fn process(&self, source: ImageSource, options: ProcessingOptions) -> ProcessedImage {
        let Ok(_permit) = self.limit.acquire().await else {
            return ProcessedImage::Original;
        };
        let processor = self.processor.clone();
        let processed = tokio::task::spawn_blocking(move || {
            let original = OriginalImage {
                path: &source.path,
                date_ticks: source.date_ticks,
                size: source.size,
            };
            processor.process(original, &options)
        })
        .await;
        processed.unwrap_or(ProcessedImage::Original)
    }
}
