//! `ProbeResult::from_ffprobe_json`: ffprobe's own answer, for the files
//! the native readers leave to it (`ProbeError::Unsupported`, ADR 0009).
//!
//! [`ProbeResult`] mirrors ffprobe's JSON (`-print_format json
//! -show_streams -show_chapters -show_format`) field for field, so the
//! answer deserializes into it with ffprobe's meanings unchanged, and the
//! normalizer turns it into media facts as it does a native probe (as
//! Jellyfin's `ProbeResultNormalizer` reads `InternalMediaInfoResult`).
//! ffprobe's fields the type has no place for are ignored. What only the
//! native readers fill stays empty: the raw tags, the attached pictures'
//! bytes, the peak bit rate and the keyframes.

use serde::Deserialize;

use crate::ChapterInfo;
use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::StreamInfo;

/// ffprobe's top level, telling a missing section from an empty one.
#[derive(Deserialize)]
struct FfprobeAnswer {
    streams: Option<Vec<StreamInfo>>,
    #[serde(default)]
    chapters: Vec<ChapterInfo>,
    format: Option<FormatInfo>,
}

impl ProbeResult {
    /// The probe ffprobe printed as `json`.
    ///
    /// # Errors
    /// `json` is not ffprobe's JSON, or has neither streams nor a format
    /// (Jellyfin's "ffprobe failed - streams and format are both null").
    pub fn from_ffprobe_json(json: &[u8]) -> Result<Self, ProbeError> {
        let answer: FfprobeAnswer = serde_json::from_slice(json)
            .map_err(|error| ProbeError::invalid("ffprobe output", error.to_string()))?;
        if answer.streams.is_none() && answer.format.is_none() {
            return Err(ProbeError::invalid(
                "ffprobe output",
                "it has neither streams nor a format",
            ));
        }
        Ok(Self {
            streams: answer.streams.unwrap_or_default(),
            chapters: answer.chapters,
            format: answer.format.unwrap_or_default(),
            ..Self::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use foxden_core::MediaInfo;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;
    use foxden_core::VideoType;

    use super::*;
    use crate::ProbedFile;
    use crate::ProbedItem;

    /// Written by hand after ffprobe 7.1's JSON writer (`ffprobe.c`
    /// `show_stream`, `show_chapters`, `show_format`): a Matroska remux
    /// with HDR10 and Dolby Vision video, DTS-HD MA 7.1 (which the native
    /// probe leaves to ffprobe), commentary, forced PGS and SDH subtitles,
    /// a font and chapters. It also carries fields `ProbeResult` has no
    /// place for (side data kinds, `probe_score`, `filename`).
    const REMUX: &[u8] = include_bytes!("../../../testdata/ffprobe/dts_hd_ma_remux.ffprobe.json");

    fn remux() -> ProbeResult {
        ProbeResult::from_ffprobe_json(REMUX).expect("the sample parses")
    }

    fn normalized(probe: &ProbeResult) -> MediaInfo {
        let file = ProbedFile {
            item: ProbedItem::Video,
            video_type: Some(VideoType::VideoFile),
            path: Path::new("/nonexistent/Sample.mkv"),
        };
        crate::media_info(probe, &file)
    }

    fn stream(info: &MediaInfo, index: i32) -> &MediaStream {
        info.streams
            .iter()
            .find(|stream| stream.index == index)
            .expect("the stream is kept")
    }

    #[test]
    fn the_answer_keeps_ffprobe_fields() {
        let probe = remux();
        assert_eq!(probe.streams.len(), 6, "every stream, the font too");
        let video = &probe.streams[0];
        assert_eq!(video.codec_name.as_deref(), Some("hevc"));
        assert_eq!(video.profile.as_deref(), Some("Main 10"));
        assert_eq!(video.level, Some(153));
        assert_eq!(video.color_transfer.as_deref(), Some("smpte2084"));
        assert_eq!(video.side_data_list.len(), 3, "unknown kinds are kept");
        let dovi = video.side_data_list[0].dovi.as_ref().expect("DOVI record");
        assert_eq!((dovi.dv_profile, dovi.dv_level), (8, 6));
        assert!(
            video.side_data_list[1].dovi.is_none() && video.side_data_list[1].cpb.is_none(),
            "mastering display metadata is no DOVI record"
        );
        let audio = &probe.streams[1];
        assert_eq!(audio.profile.as_deref(), Some("DTS-HD MA"));
        assert_eq!(audio.channels, Some(8));
        assert_eq!(audio.disposition.original, 1);
        assert_eq!(probe.chapters.len(), 3);
        assert_eq!(probe.chapters[1].id, -2_915_472_200_196_433_619);
        assert_eq!(probe.format.nb_streams, 6);
        assert_eq!(probe.format.duration.as_deref(), Some("1425.008000"));
        assert!(
            probe.raw_tags == crate::RawTags::default() && probe.pictures.is_empty(),
            "ffprobe gives no raw tags or picture bytes"
        );
        assert!(
            probe.peak_bitrate.is_none() && probe.keyframes.is_none(),
            "nor a peak bit rate or keyframes"
        );
    }

    #[test]
    fn the_answer_gives_the_media_facts() {
        let info = normalized(&remux());
        assert_eq!(info.container.as_deref(), Some("mkv"));
        assert_eq!(info.run_time_ticks, Some(14_250_080_000));
        assert_eq!(
            info.bitrate,
            Some(57_860_000),
            "the streams' sum: the container's rate went to the video (InferTotalBitrate)"
        );
        assert_eq!(info.size, Some(9_460_628_112));
        assert_eq!(info.metadata.name.as_deref(), Some("Sample"));

        let video = stream(&info, 0);
        assert_eq!(video.kind, MediaStreamType::Video);
        assert_eq!(video.codec.as_deref(), Some("hevc"));
        assert_eq!(
            video.bit_rate,
            Some(53_112_000),
            "the container's, before mkvmerge's BPS tag (GetMediaStream)"
        );
        assert_eq!(video.bit_depth, Some(10));
        assert_eq!(video.video.width, Some(3840));
        assert_eq!(video.video.aspect_ratio.as_deref(), Some("16:9"));
        let rate = video.video.average_frame_rate.expect("frame rate");
        assert!((rate - 23.976).abs() < 0.001, "24000/1001: {rate}");
        assert_eq!(video.video.color_primaries.as_deref(), Some("bt2020"));
        let dovi = video.video.dolby_vision.as_ref().expect("Dolby Vision");
        assert_eq!(
            (dovi.profile, dovi.level, dovi.bl_signal_compatibility_id),
            (8, 6, 1)
        );

        let surround = stream(&info, 1);
        assert_eq!(surround.codec.as_deref(), Some("dts"));
        assert_eq!(surround.profile.as_deref(), Some("DTS-HD MA"));
        assert_eq!(surround.audio.channels, Some(8));
        assert_eq!(surround.audio.channel_layout.as_deref(), Some("7.1"));
        assert_eq!(surround.audio.sample_rate, Some(48_000));
        assert_eq!(surround.bit_depth, Some(24));
        assert_eq!(surround.bit_rate, Some(4_524_000));
        assert_eq!(surround.language.as_deref(), Some("eng"));
        assert_eq!(surround.title.as_deref(), Some("Surround 7.1"));
        assert!(surround.flags.is_default);

        let commentary = stream(&info, 2);
        assert_eq!(commentary.bit_rate, Some(224_000));
        assert_eq!(commentary.title.as_deref(), Some("Commentary"));
        assert!(!commentary.flags.is_default);

        let forced = stream(&info, 3);
        assert_eq!(forced.codec.as_deref(), Some("PGSSUB"));
        assert_eq!(forced.language.as_deref(), Some("ger"));
        assert!(forced.flags.is_forced);
        let sdh = stream(&info, 4);
        assert_eq!(sdh.codec.as_deref(), Some("subrip"));
        assert!(sdh.flags.is_hearing_impaired);

        assert_eq!(info.streams.len(), 5, "the font is an attachment");
        let font = info.attachments.first().expect("the font");
        assert_eq!(font.file_name.as_deref(), Some("SampleSans.ttf"));
        assert_eq!(font.mime_type.as_deref(), Some("font/ttf"));

        let chapters: Vec<(i64, Option<&str>)> = info
            .chapters
            .iter()
            .map(|chapter| (chapter.start_position_ticks, chapter.name.as_deref()))
            .collect();
        assert_eq!(
            chapters,
            [
                (0, Some("Opening")),
                (900_000_000, Some("Part A")),
                (13_350_080_000, Some("Ending")),
            ]
        );
    }

    #[test]
    fn older_dovi_records_have_no_compression() {
        // ffprobe before 7.1 prints no `dv_md_compression`.
        let json = br#"{"streams": [{"index": 0, "codec_type": "video",
            "side_data_list": [{"side_data_type": "DOVI configuration record",
            "dv_version_major": 1, "dv_version_minor": 0, "dv_profile": 5,
            "dv_level": 6, "rpu_present_flag": 1, "el_present_flag": 0,
            "bl_present_flag": 1, "dv_bl_signal_compatibility_id": 0}]}]}"#;
        let probe = ProbeResult::from_ffprobe_json(json).expect("parses");
        let dovi = probe.streams[0].side_data_list[0]
            .dovi
            .as_ref()
            .expect("the record is read");
        assert_eq!(dovi.dv_profile, 5);
        assert_eq!(dovi.dv_md_compression, "");
    }

    #[test]
    fn empty_and_broken_answers_fail() {
        assert!(
            matches!(
                ProbeResult::from_ffprobe_json(b"{\n\n}\n"),
                Err(ProbeError::Invalid { .. })
            ),
            "what ffprobe prints for a file it cannot open"
        );
        assert!(matches!(
            ProbeResult::from_ffprobe_json(b"{\"streams\": [{\"index\": "),
            Err(ProbeError::Invalid { .. })
        ));
        let format_only = ProbeResult::from_ffprobe_json(br#"{"format": {"nb_streams": 0}}"#)
            .expect("a format alone is an answer");
        assert!(format_only.streams.is_empty());
    }
}
