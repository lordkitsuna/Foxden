//! `MediaOptions`: what a playback decision is asked for.

use foxden_core::ItemId;

use crate::device_profile::DeviceProfile;
use crate::device_profile::EncodingContext;
use crate::media_source::MediaSource;
use crate::profile_matching::ProfileBitrates;

/// The request: the item's sources, the device and the client's limits.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Jellyfin's options have these switches"
)]
pub struct MediaOptions {
    pub enable_direct_play: bool,
    pub enable_direct_stream: bool,
    pub force_direct_play: bool,
    pub force_direct_stream: bool,
    pub allow_audio_stream_copy: bool,
    pub allow_video_stream_copy: bool,
    pub always_burn_in_subtitle_when_transcoding: bool,
    /// ADR 0019: bitrate limits are checked against the peak bitrate
    /// when it is known and higher than the average.
    pub use_peak_bitrate: bool,
    /// Empty when the request names no item.
    pub item_id: Option<ItemId>,
    pub media_sources: Vec<MediaSource>,
    pub profile: DeviceProfile,
    pub media_source_id: Option<String>,
    pub device_id: Option<String>,
    pub max_audio_channels: Option<i32>,
    pub max_bitrate: Option<i32>,
    pub context: EncodingContext,
    pub audio_transcoding_bitrate: Option<i32>,
    pub audio_stream_index: Option<i32>,
    pub subtitle_stream_index: Option<i32>,
}

impl MediaOptions {
    /// Options for `profile` with Jellyfin's defaults: streaming context,
    /// direct play and direct stream allowed, nothing forced.
    #[must_use]
    pub fn new(profile: DeviceProfile) -> Self {
        Self {
            enable_direct_play: true,
            enable_direct_stream: true,
            force_direct_play: false,
            force_direct_stream: false,
            allow_audio_stream_copy: false,
            allow_video_stream_copy: false,
            always_burn_in_subtitle_when_transcoding: false,
            use_peak_bitrate: false,
            item_id: None,
            media_sources: Vec::new(),
            profile,
            media_source_id: None,
            device_id: None,
            max_audio_channels: None,
            max_bitrate: None,
            context: EncodingContext::Streaming,
            audio_transcoding_bitrate: None,
            audio_stream_index: None,
            subtitle_stream_index: None,
        }
    }

    /// `GetMaxBitrate`: the requested limit, else the profile's for the
    /// context (static music has its own). Never absent: the profile's
    /// bitrates have defaults.
    #[must_use]
    pub fn max_bitrate(&self, is_audio: bool) -> i32 {
        if let Some(requested) = self.max_bitrate {
            return requested;
        }
        let bitrates = ProfileBitrates::of(&self.profile);
        match (self.context, is_audio) {
            (EncodingContext::Static, true) => bitrates.max_static_music,
            (EncodingContext::Static, false) => bitrates.max_static,
            (EncodingContext::Streaming, _) => bitrates.max_streaming,
        }
    }

    /// The source id the request is limited to (`None` when empty).
    pub(crate) fn wanted_source_id(&self) -> Option<&str> {
        self.media_source_id.as_deref().filter(|id| !id.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::MediaOptions;
    use crate::device_profile::DeviceProfile;
    use crate::device_profile::EncodingContext;

    #[test]
    fn max_bitrate() {
        let profile = DeviceProfile {
            max_streaming_bitrate: Some(1),
            max_static_bitrate: Some(2),
            max_static_music_bitrate: Some(3),
            ..DeviceProfile::default()
        };
        let mut options = MediaOptions::new(profile);
        assert_eq!(options.max_bitrate(true), 1);
        options.context = EncodingContext::Static;
        assert_eq!(options.max_bitrate(true), 3);
        assert_eq!(options.max_bitrate(false), 2);
        options.profile.max_static_music_bitrate = None;
        assert_eq!(options.max_bitrate(true), 8_000_000, "the default");
        options.max_bitrate = Some(9);
        assert_eq!(options.max_bitrate(false), 9);
    }
}
