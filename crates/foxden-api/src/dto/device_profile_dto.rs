//! A client's `DeviceProfile` DTO as foxden-media's profile model.
//!
//! The enums on both sides carry Jellyfin's names, so they convert by
//! name; a client leaving out a condition's value sends an empty one.

use foxden_media::device_profile;
use foxden_media::device_profile::CodecType;
use foxden_media::device_profile::ConditionProperty;
use foxden_media::device_profile::ConditionType;
use foxden_media::device_profile::EncodingContext;
use foxden_media::device_profile::ProfileType;
use foxden_media::device_profile::StreamProtocol;
use foxden_media::device_profile::SubtitleDeliveryMethod;
use foxden_media::device_profile::TranscodeSeekInfo;
use foxden_model::generated::objects;

/// The profile the client sent, in foxden-media's model.
#[must_use]
pub fn to_media_profile(dto: &objects::DeviceProfile) -> device_profile::DeviceProfile {
    device_profile::DeviceProfile {
        name: dto.name.clone(),
        id: dto.id.map(|id| id.to_string()),
        max_streaming_bitrate: dto.max_streaming_bitrate,
        max_static_bitrate: dto.max_static_bitrate,
        music_streaming_transcoding_bitrate: dto.music_streaming_transcoding_bitrate,
        max_static_music_bitrate: dto.max_static_music_bitrate,
        direct_play_profiles: dto
            .direct_play_profiles
            .iter()
            .map(direct_play_profile)
            .collect(),
        transcoding_profiles: dto
            .transcoding_profiles
            .iter()
            .map(transcoding_profile)
            .collect(),
        container_profiles: dto
            .container_profiles
            .iter()
            .map(container_profile)
            .collect(),
        codec_profiles: dto.codec_profiles.iter().map(codec_profile).collect(),
        subtitle_profiles: dto.subtitle_profiles.iter().map(subtitle_profile).collect(),
    }
}

/// The foxden-media value with the same Jellyfin name.
fn by_name<T>(name: &str, lookup: fn(&str) -> Option<T>) -> T {
    lookup(name).expect("foxden-media mirrors the wire enum")
}

fn direct_play_profile(dto: &objects::DirectPlayProfile) -> device_profile::DirectPlayProfile {
    device_profile::DirectPlayProfile {
        container: dto.container.clone(),
        audio_codec: dto.audio_codec.clone(),
        video_codec: dto.video_codec.clone(),
        kind: by_name(dto.r#type.as_str(), ProfileType::from_name),
    }
}

fn transcoding_profile(dto: &objects::TranscodingProfile) -> device_profile::TranscodingProfile {
    device_profile::TranscodingProfile {
        container: dto.container.clone(),
        kind: by_name(dto.r#type.as_str(), ProfileType::from_name),
        video_codec: dto.video_codec.clone(),
        audio_codec: dto.audio_codec.clone(),
        protocol: by_name(dto.protocol.as_str(), StreamProtocol::from_name),
        estimate_content_length: dto.estimate_content_length,
        enable_mpegts_m2ts_mode: dto.enable_mpegts_m_2_ts_mode,
        transcode_seek_info: by_name(
            dto.transcode_seek_info.as_str(),
            TranscodeSeekInfo::from_name,
        ),
        copy_timestamps: dto.copy_timestamps,
        context: by_name(dto.context.as_str(), EncodingContext::from_name),
        enable_subtitles_in_manifest: dto.enable_subtitles_in_manifest,
        max_audio_channels: dto.max_audio_channels.clone(),
        min_segments: dto.min_segments,
        segment_length: dto.segment_length,
        break_on_non_key_frames: dto.break_on_non_key_frames,
        conditions: conditions(&dto.conditions),
        enable_audio_vbr_encoding: dto.enable_audio_vbr_encoding,
    }
}

fn container_profile(dto: &objects::ContainerProfile) -> device_profile::ContainerProfile {
    device_profile::ContainerProfile {
        kind: by_name(dto.r#type.as_str(), ProfileType::from_name),
        conditions: conditions(&dto.conditions),
        container: dto.container.clone(),
        sub_container: dto.sub_container.clone(),
    }
}

fn codec_profile(dto: &objects::CodecProfile) -> device_profile::CodecProfile {
    device_profile::CodecProfile {
        kind: by_name(dto.r#type.as_str(), CodecType::from_name),
        conditions: conditions(&dto.conditions),
        apply_conditions: conditions(&dto.apply_conditions),
        codec: dto.codec.clone(),
        container: dto.container.clone(),
        sub_container: dto.sub_container.clone(),
    }
}

fn subtitle_profile(dto: &objects::SubtitleProfile) -> device_profile::SubtitleProfile {
    device_profile::SubtitleProfile {
        format: dto.format.clone(),
        method: by_name(dto.method.as_str(), SubtitleDeliveryMethod::from_name),
        didl_mode: dto.didl_mode.clone(),
        language: dto.language.clone(),
        container: dto.container.clone(),
    }
}

fn conditions(dtos: &[objects::ProfileCondition]) -> Vec<device_profile::ProfileCondition> {
    dtos.iter()
        .map(|dto| device_profile::ProfileCondition {
            condition: by_name(dto.condition.as_str(), ConditionType::from_name),
            property: by_name(dto.property.as_str(), ConditionProperty::from_name),
            value: dto.value.clone().unwrap_or_default(),
            is_required: dto.is_required,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use foxden_media::device_profile::CodecType;
    use foxden_media::device_profile::ConditionProperty;
    use foxden_media::device_profile::ConditionType;
    use foxden_media::device_profile::EncodingContext;
    use foxden_media::device_profile::ProfileType;
    use foxden_media::device_profile::StreamProtocol;
    use foxden_media::device_profile::SubtitleDeliveryMethod;
    use foxden_media::device_profile::TranscodeSeekInfo;
    use foxden_model::generated::enums;

    /// Every wire value has a foxden-media twin.
    #[test]
    fn enums_mirror_the_wire() {
        fn mirrored<W: Copy, M>(
            wire: &[W],
            name: fn(W) -> &'static str,
            lookup: fn(&str) -> Option<M>,
        ) {
            for value in wire {
                assert!(lookup(name(*value)).is_some(), "{}", name(*value));
            }
        }
        mirrored(
            enums::DlnaProfileType::ALL,
            enums::DlnaProfileType::as_str,
            ProfileType::from_name,
        );
        mirrored(
            enums::CodecType::ALL,
            enums::CodecType::as_str,
            CodecType::from_name,
        );
        mirrored(
            enums::ProfileConditionType::ALL,
            enums::ProfileConditionType::as_str,
            ConditionType::from_name,
        );
        mirrored(
            enums::ProfileConditionValue::ALL,
            enums::ProfileConditionValue::as_str,
            ConditionProperty::from_name,
        );
        mirrored(
            enums::MediaStreamProtocol::ALL,
            enums::MediaStreamProtocol::as_str,
            StreamProtocol::from_name,
        );
        mirrored(
            enums::TranscodeSeekInfo::ALL,
            enums::TranscodeSeekInfo::as_str,
            TranscodeSeekInfo::from_name,
        );
        mirrored(
            enums::EncodingContext::ALL,
            enums::EncodingContext::as_str,
            EncodingContext::from_name,
        );
        mirrored(
            enums::SubtitleDeliveryMethod::ALL,
            enums::SubtitleDeliveryMethod::as_str,
            SubtitleDeliveryMethod::from_name,
        );
        assert_eq!(
            ConditionProperty::ALL.len(),
            enums::ProfileConditionValue::ALL.len()
        );
    }
}
