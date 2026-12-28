//! `ProbeOptions`: how a scan, or a one-item refresh, probes its media
//! files.

use std::path::Path;

use foxden_core::EmbeddedSubtitleOptions;
use foxden_db::Database;

use crate::IoPermits;
use crate::build::ChapterSettings;
use crate::build::ImageFetchers;
use crate::build::RefreshTargets;
use crate::build::fallback_probe::FallbackProbe;
use crate::build::probe_hook::ProbeHook;
use crate::metadata::AudioTagOptions;
use crate::metadata::EmbeddedVideoOptions;
use crate::metadata::PersonIds;
use crate::walk::FolderTree;

/// How probing runs.
#[derive(Debug, Clone)]
pub struct ProbeOptions<'a> {
    /// Extracted cover art goes below it (`extracted-audio-images`).
    pub cache_dir: &'a std::path::Path,
    /// The scan's budget of file operations.
    pub permits: &'a IoPermits,
    /// From the library options.
    pub tag_options: AudioTagOptions,
    pub person_ids: PersonIds<'a>,
    /// Run on each file the native probe read.
    pub hook: Option<&'a ProbeHook>,
    /// Probes the files the native probe does not read (the server's
    /// ffprobe, ADR 0009); without it they keep no media facts.
    pub fallback: Option<&'a FallbackProbe>,
    /// Jellyfin's `InternalMetadataPath`, where an item's downloaded and
    /// uploaded subtitles are looked for too.
    pub metadata_dir: &'a Path,
    /// A metadata refresh's items and options: those it reprobes are
    /// probed even when unchanged (none for a plain scan).
    pub refresh: Option<&'a RefreshTargets>,
    /// Dummy chapters and chapter names.
    pub chapters: &'a ChapterSettings,
    /// The library's `AllowEmbeddedSubtitles`: which of a video's own
    /// subtitle streams are kept (sidecars always are).
    pub embedded_subtitles: EmbeddedSubtitleOptions,
    /// The library's switches for a video's embedded title and numbers.
    pub embedded_video: EmbeddedVideoOptions,
    /// Whether the pictures embedded in a file become its images
    /// (`Embedded Image Extractor`, `Image Extractor`).
    pub image_fetchers: ImageFetchers<'a>,
    /// The scan's walk: the folders it listed are not read again for
    /// sidecars (none for a one-item refresh).
    pub walked: &'a [FolderTree],
    /// Where an unchanged video whose sidecars changed finds its stored
    /// streams: only its sidecars are probed then (none: the video is
    /// probed again whole).
    pub database: Option<&'a Database>,
}
