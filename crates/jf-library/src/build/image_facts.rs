//! `read_image_facts`: sizes and blurhashes of the scanned items' images.
//!
//! Jellyfin fills them when an item is saved (`UpdateImagesAsync`) for
//! images that lack them or whose file changed. Scans carry them over
//! while a file is unchanged, so only new and changed files are decoded,
//! `parallelism` at once on blocking threads. A file that cannot be read
//! keeps a size of 0 and an empty blurhash, so it is not tried again
//! until it changes (Jellyfin retries on every save). URLs (NFO images
//! not fetched yet) are skipped.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use jf_images::ImageFacts;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::build::ScannedItem;

/// One image to read: where it is in the scan, and its file.
struct FactsJob {
    item: usize,
    image: usize,
    path: PathBuf,
}

/// What reading an image gave.
struct FactsFound {
    item: usize,
    image: usize,
    facts: Option<ImageFacts>,
}

/// Reads the images of `items` that have no blurhash yet.
pub async fn read_image_facts(items: &mut [ScannedItem], parallelism: usize) {
    let mut jobs = Vec::new();
    for (item_index, scanned) in items.iter().enumerate() {
        for (image_index, image) in scanned.item.images.iter().enumerate() {
            let path = Path::new(&image.path);
            if image.blurhash.is_none() && path.is_absolute() {
                jobs.push(FactsJob {
                    item: item_index,
                    image: image_index,
                    path: path.to_owned(),
                });
            }
        }
    }
    for found in run_reads(jobs, parallelism).await {
        let image = &mut items[found.item].item.images[found.image];
        let facts = found.facts.unwrap_or(ImageFacts {
            width: 0,
            height: 0,
            blurhash: String::new(),
        });
        image.width = i32::try_from(facts.width).unwrap_or(0);
        image.height = i32::try_from(facts.height).unwrap_or(0);
        image.blurhash = Some(facts.blurhash);
    }
}

async fn run_reads(jobs: Vec<FactsJob>, parallelism: usize) -> Vec<FactsFound> {
    let semaphore = Arc::new(Semaphore::new(parallelism.max(1)));
    let mut tasks = JoinSet::new();
    for job in jobs {
        let semaphore = Arc::clone(&semaphore);
        tasks.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            tokio::task::spawn_blocking(move || read(job)).await
        });
    }
    let mut found = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok(Ok(read)) = joined {
            found.push(read);
        }
    }
    found
}

fn read(job: FactsJob) -> FactsFound {
    let facts = match ImageFacts::read(&job.path) {
        Ok(facts) => Some(facts),
        Err(error) => {
            tracing::warn!(file = %job.path.display(), %error, "cannot read an image");
            None
        }
    };
    FactsFound {
        item: job.item,
        image: job.image,
        facts,
    }
}
