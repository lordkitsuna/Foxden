//! `ImageService`: item image processing off the async threads, at most
//! `ParallelImageEncodingLimit` encodes at once (Jellyfin's
//! `ImageProcessor` semaphore; 0 means one per processor). Cached images
//! are found without waiting for a slot, and one image is encoded once:
//! requests for it meanwhile wait, then find it cached.

use std::path::Path;
use std::path::PathBuf;

use foxden_images::ImageProcessor;
use foxden_images::ImageSize;
use foxden_images::Lookup;
use foxden_images::OriginalImage;
use foxden_images::ProcessedImage;
use foxden_images::ProcessingOptions;
use tokio::sync::Semaphore;

use crate::KeyGates;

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
    /// One encode per cache file.
    encodes: KeyGates<PathBuf>,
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
            encodes: KeyGates::default(),
        }
    }

    /// The file to send for `source` with `options`.
    pub async fn process(&self, source: ImageSource, options: ProcessingOptions) -> ProcessedImage {
        let found = self
            .run(source.clone(), options.clone(), ImageProcessor::lookup)
            .await;
        let cache_file = match found {
            Some(Lookup::Found(processed)) => return processed,
            Some(Lookup::Missing { path, .. }) => path,
            None => return ProcessedImage::Original,
        };
        let _turn = self.encodes.turn(cache_file).await;
        let Ok(_permit) = self.limit.acquire().await else {
            return ProcessedImage::Original;
        };
        // Another request may have encoded it while this one waited.
        self.run(source, options, ImageProcessor::process)
            .await
            .unwrap_or(ProcessedImage::Original)
    }

    /// `work` on a blocking thread; `None` when the thread failed.
    async fn run<T: Send + 'static>(
        &self,
        source: ImageSource,
        options: ProcessingOptions,
        work: fn(&ImageProcessor, OriginalImage<'_>, &ProcessingOptions) -> T,
    ) -> Option<T> {
        let processor = self.processor.clone();
        tokio::task::spawn_blocking(move || {
            let original = OriginalImage {
                path: &source.path,
                date_ticks: source.date_ticks,
                size: source.size,
            };
            work(&processor, original, &options)
        })
        .await
        .ok()
    }
}
