//! `DeviceProfile`: what a client says it plays (Jellyfin's
//! `MediaBrowser.Model.Dlna` profile classes), the input of playback
//! decisions. The API converts its wire DTOs into these.

/// Declares an enum written by its Jellyfin name, with `ALL` (declaration
/// order, so `ALL[n]` is the .NET value `n`), `as_str` and a lookup that
/// ignores case.
macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$variant_meta:meta])* $variant:ident = $text:literal, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$variant_meta])* $variant, )+
        }

        impl $name {
            /// Every value, in .NET's numeric order.
            pub const ALL: &'static [Self] = &[$( Self::$variant, )+];

            /// Jellyfin's name.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => $text, )+
                }
            }

            /// The value named `text`, ignoring ASCII case.
            #[must_use]
            pub fn from_name(text: &str) -> Option<Self> {
                Self::ALL
                    .iter()
                    .copied()
                    .find(|value| value.as_str().eq_ignore_ascii_case(text))
            }
        }
    };
}

wire_enum! {
    /// `DlnaProfileType`.
    pub enum ProfileType {
        Audio = "Audio",
        Video = "Video",
        Photo = "Photo",
        Subtitle = "Subtitle",
        Lyric = "Lyric",
    }
}

wire_enum! {
    /// `CodecType`: which streams a codec profile constrains.
    pub enum CodecType {
        Video = "Video",
        VideoAudio = "VideoAudio",
        Audio = "Audio",
    }
}

wire_enum! {
    /// `ProfileConditionType`.
    pub enum ConditionType {
        Equals = "Equals",
        NotEquals = "NotEquals",
        LessThanEqual = "LessThanEqual",
        GreaterThanEqual = "GreaterThanEqual",
        EqualsAny = "EqualsAny",
    }
}

wire_enum! {
    /// `ProfileConditionValue`: the stream property a condition checks.
    /// (.NET skips 15; `ALL` is not used for numbers here.)
    pub enum ConditionProperty {
        AudioChannels = "AudioChannels",
        AudioBitrate = "AudioBitrate",
        AudioProfile = "AudioProfile",
        Width = "Width",
        Height = "Height",
        Has64BitOffsets = "Has64BitOffsets",
        PacketLength = "PacketLength",
        VideoBitDepth = "VideoBitDepth",
        VideoBitrate = "VideoBitrate",
        VideoFramerate = "VideoFramerate",
        VideoLevel = "VideoLevel",
        VideoProfile = "VideoProfile",
        VideoTimestamp = "VideoTimestamp",
        IsAnamorphic = "IsAnamorphic",
        RefFrames = "RefFrames",
        NumAudioStreams = "NumAudioStreams",
        NumVideoStreams = "NumVideoStreams",
        IsSecondaryAudio = "IsSecondaryAudio",
        VideoCodecTag = "VideoCodecTag",
        IsAvc = "IsAvc",
        IsInterlaced = "IsInterlaced",
        AudioSampleRate = "AudioSampleRate",
        AudioBitDepth = "AudioBitDepth",
        VideoRangeType = "VideoRangeType",
        NumStreams = "NumStreams",
    }
}

wire_enum! {
    /// `VideoRangeType`: the dynamic range of a video stream.
    pub enum VideoRangeType {
        Unknown = "Unknown",
        Sdr = "SDR",
        Hdr10 = "HDR10",
        Hlg = "HLG",
        Dovi = "DOVI",
        DoviWithHdr10 = "DOVIWithHDR10",
        DoviWithHlg = "DOVIWithHLG",
        DoviWithSdr = "DOVIWithSDR",
        DoviWithEl = "DOVIWithEL",
        DoviWithHdr10Plus = "DOVIWithHDR10Plus",
        DoviWithElHdr10Plus = "DOVIWithELHDR10Plus",
        DoviInvalid = "DOVIInvalid",
        Hdr10Plus = "HDR10Plus",
    }
}

wire_enum! {
    /// `SubtitleDeliveryMethod`.
    pub enum SubtitleDeliveryMethod {
        Encode = "Encode",
        Embed = "Embed",
        External = "External",
        Hls = "Hls",
        Drop = "Drop",
    }
}

wire_enum! {
    /// `MediaStreamProtocol`.
    pub enum StreamProtocol {
        Http = "http",
        Hls = "hls",
    }
}

wire_enum! {
    /// `TranscodeSeekInfo`.
    pub enum TranscodeSeekInfo {
        Auto = "Auto",
        Bytes = "Bytes",
    }
}

wire_enum! {
    /// `EncodingContext`.
    pub enum EncodingContext {
        Streaming = "Streaming",
        Static = "Static",
    }
}

/// `ProfileCondition`: one property compared with a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileCondition {
    pub condition: ConditionType,
    pub property: ConditionProperty,
    /// The value as the client wrote it (`|`-separated for `EqualsAny`).
    pub value: String,
    pub is_required: bool,
}

/// `DirectPlayProfile`: containers and codecs played as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectPlayProfile {
    /// Comma-separated; a leading `-` excludes.
    pub container: String,
    pub audio_codec: Option<String>,
    pub video_codec: Option<String>,
    pub kind: ProfileType,
}

/// `CodecProfile`: conditions on streams of some codecs in some
/// containers, applied when `apply_conditions` hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecProfile {
    pub kind: CodecType,
    pub conditions: Vec<ProfileCondition>,
    pub apply_conditions: Vec<ProfileCondition>,
    pub codec: Option<String>,
    pub container: Option<String>,
    pub sub_container: Option<String>,
}

/// `ContainerProfile`: conditions on a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerProfile {
    pub kind: ProfileType,
    pub conditions: Vec<ProfileCondition>,
    pub container: Option<String>,
    pub sub_container: Option<String>,
}

/// `SubtitleProfile`: a subtitle format the client takes, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleProfile {
    pub format: Option<String>,
    pub method: SubtitleDeliveryMethod,
    pub didl_mode: Option<String>,
    pub language: Option<String>,
    pub container: Option<String>,
}

/// `TranscodingProfile`: what the client takes when transcoding.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Jellyfin's profile has these switches"
)]
pub struct TranscodingProfile {
    pub container: String,
    pub kind: ProfileType,
    pub video_codec: String,
    pub audio_codec: String,
    pub protocol: StreamProtocol,
    pub estimate_content_length: bool,
    pub enable_mpegts_m2ts_mode: bool,
    pub transcode_seek_info: TranscodeSeekInfo,
    pub copy_timestamps: bool,
    pub context: EncodingContext,
    pub enable_subtitles_in_manifest: bool,
    pub max_audio_channels: Option<String>,
    pub min_segments: i32,
    pub segment_length: i32,
    pub break_on_non_key_frames: bool,
    pub conditions: Vec<ProfileCondition>,
    /// Jellyfin's default is on.
    pub enable_audio_vbr_encoding: bool,
}

/// `DeviceProfile`. Bitrates the client left out are `None`
/// ([`crate::ProfileBitrates`] fills in Jellyfin's defaults).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceProfile {
    pub name: Option<String>,
    /// The id as 32 hex digits (.NET's `N` form).
    pub id: Option<String>,
    pub max_streaming_bitrate: Option<i32>,
    pub max_static_bitrate: Option<i32>,
    pub music_streaming_transcoding_bitrate: Option<i32>,
    pub max_static_music_bitrate: Option<i32>,
    pub direct_play_profiles: Vec<DirectPlayProfile>,
    pub transcoding_profiles: Vec<TranscodingProfile>,
    pub container_profiles: Vec<ContainerProfile>,
    pub codec_profiles: Vec<CodecProfile>,
    pub subtitle_profiles: Vec<SubtitleProfile>,
}

#[cfg(test)]
mod tests {
    use super::ConditionType;
    use super::VideoRangeType;

    #[test]
    fn names_ignore_case() {
        assert_eq!(
            VideoRangeType::from_name("doviwithhdr10"),
            Some(VideoRangeType::DoviWithHdr10)
        );
        assert_eq!(VideoRangeType::DoviWithHdr10.as_str(), "DOVIWithHDR10");
        assert_eq!(
            VideoRangeType::ALL[5],
            VideoRangeType::DoviWithHdr10,
            ".NET numbering"
        );
        assert_eq!(
            ConditionType::from_name("equalsany"),
            Some(ConditionType::EqualsAny)
        );
        assert_eq!(ConditionType::from_name("Greater"), None);
    }
}
