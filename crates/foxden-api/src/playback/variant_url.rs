//! The variant playlist URL of a master playlist: "main.m3u8" (or
//! "live.m3u8" for a source without a runtime) and the request's query,
//! amended as `DynamicHlsHelper.GetMasterPlaylistInternal` amends it.

use foxden_media::EncodingJob;
use foxden_media::master_playlist::ExtraVariant;

/// Characters `UrlEncoder.Default` leaves as they are besides ASCII
/// letters and digits.
const URL_SAFE: &[u8] = b"-._~!$()*,;@";

/// The variant URL for `job`; `raw_query` is the request's query string
/// as received (without `?`).
#[must_use]
pub fn variant_url(raw_query: Option<&str>, job: &EncodingJob) -> String {
    let mut query = raw_query.map(|raw| format!("?{raw}")).unwrap_or_default();
    // The universal audio service may ask a codec other than the one the
    // query names: the query is rebuilt with the output codec.
    let output_audio = job.output_audio_codec.as_deref().unwrap_or_default();
    let pairs = parse_query(&query);
    let requested_audio = pairs
        .iter()
        .find(|pair| pair.key.eq_ignore_ascii_case("AudioCodec"))
        .map(|pair| pair.values.join(","))
        .unwrap_or_default();
    if !output_audio.eq_ignore_ascii_case(&requested_audio) {
        query = with_audio_codec(pairs, output_audio);
    }
    let request = &job.request;
    if let Some(container) = request
        .segment_container
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        && !contains_ignoring_case(&query, "SegmentContainer")
    {
        query = format!("{query}&SegmentContainer={container}");
    }
    if let Some(reasons) = request
        .transcode_reasons
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        && !contains_ignoring_case(&query, "TranscodeReasons=")
    {
        query = format!("{query}&TranscodeReasons={reasons}");
    }
    // Rotation survives only fMP4 remuxing.
    let rotated = job
        .video_stream
        .as_ref()
        .is_some_and(|stream| stream.video.rotation.unwrap_or(0) != 0);
    let segment_container = request.segment_container.as_deref().unwrap_or_default();
    if rotated
        && job.copies_video()
        && !segment_container.trim().is_empty()
        && !segment_container.eq_ignore_ascii_case("mp4")
    {
        query.push_str("&AllowVideoStreamCopy=false");
    }
    let base = if job.media_source.run_time_ticks.is_some() {
        "main.m3u8"
    } else {
        "live.m3u8"
    };
    format!("{base}{query}")
}

/// The URL of an entry after the main one: `variant_url` with its query
/// amended as `GetMasterPlaylistInternal` amends it for that entry.
/// Jellyfin amends one shared query, so an H.264 entry after an HEVC one
/// also carries `hevc-profile=main`; each entry here gets only its own
/// keys.
#[must_use]
pub fn extra_variant_url(variant_url: &str, variant: ExtraVariant) -> String {
    let (base, query) = variant_url.split_once('?').unwrap_or((variant_url, ""));
    let set = |key: &str, value: String| QueryKey {
        key: key.to_owned(),
        values: vec![value],
    };
    let mut values = Vec::new();
    match variant {
        ExtraVariant::Sdr(codec) => {
            values.push(set("VideoCodec", codec.as_str().to_owned()));
            if let Some(key) = codec.profile_key() {
                values.push(set(key, "main".to_owned()));
            }
            values.push(set("AllowVideoStreamCopy", "false".to_owned()));
        }
        ExtraVariant::LowerBitrate { video_bitrate, .. } => {
            values.push(set("VideoBitrate", video_bitrate.to_string()));
        }
    }
    format!("{base}{}", with_values(parse_query(query), values))
}

/// One key of `QueryHelpers.ParseQuery` with all its values.
#[derive(Debug, Clone, PartialEq, Eq)]
struct QueryKey {
    key: String,
    values: Vec<String>,
}

/// `QueryHelpers.ParseQuery`: keys merged ignoring case under their first
/// spelling, in order of first appearance; `+` is a space.
fn parse_query(query: &str) -> Vec<QueryKey> {
    let raw = query.strip_prefix('?').unwrap_or(query);
    let mut keys: Vec<QueryKey> = Vec::new();
    for (key, value) in form_urlencoded::parse(raw.as_bytes()) {
        if let Some(known) = keys
            .iter_mut()
            .find(|known| known.key.eq_ignore_ascii_case(&key))
        {
            known.values.push(value.into_owned());
        } else {
            keys.push(QueryKey {
                key: key.into_owned(),
                values: vec![value.into_owned()],
            });
        }
    }
    keys
}

/// `QueryHelpers.AddQueryString("", query)` after
/// `query["AudioCodec"] = codec`.
fn with_audio_codec(keys: Vec<QueryKey>, codec: &str) -> String {
    let codec = QueryKey {
        key: "AudioCodec".to_owned(),
        values: vec![codec.to_owned()],
    };
    with_values(keys, vec![codec])
}

/// `QueryHelpers.AddQueryString("", query)` after `query[key] = value`
/// for each of `set`, in order: a key already there (ignoring case)
/// keeps its place and spelling, a new one goes last.
fn with_values(mut keys: Vec<QueryKey>, set: Vec<QueryKey>) -> String {
    for value in set {
        match keys
            .iter_mut()
            .find(|known| known.key.eq_ignore_ascii_case(&value.key))
        {
            Some(known) => known.values = value.values,
            None => keys.push(value),
        }
    }
    let mut query = String::new();
    for known in &keys {
        for value in &known.values {
            query.push(if query.is_empty() { '?' } else { '&' });
            query.push_str(&url_encode(&known.key));
            query.push('=');
            query.push_str(&url_encode(value));
        }
    }
    query
}

/// `UrlEncoder.Default.Encode`: UTF-8 percent-encoding of everything but
/// letters, digits and [`URL_SAFE`].
fn url_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || URL_SAFE.contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn contains_ignoring_case(text: &str, needle: &str) -> bool {
    text.to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_query_is_rebuilt_with_the_output_codec() {
        let keys = super::parse_query(
            "?DeviceId=QQ%3D%3D&audioCodec=aac&AudioCodec=mp3&x=a+b&VideoCodec=av1,hevc",
        );
        assert_eq!(
            super::with_audio_codec(keys, "copy"),
            "?DeviceId=QQ%3D%3D&audioCodec=copy&x=a%20b&VideoCodec=av1,hevc"
        );
        assert_eq!(
            super::with_audio_codec(super::parse_query(""), "copy"),
            "?AudioCodec=copy"
        );
    }

    #[test]
    fn extra_entries_amend_their_own_keys() {
        use foxden_media::master_playlist::ExtraVariant;
        use foxden_media::master_playlist::SdrCodec;

        let url = "main.m3u8?videoCodec=hevc,h264&AllowVideoStreamCopy=true&x=1";
        assert_eq!(
            super::extra_variant_url(url, ExtraVariant::Sdr(SdrCodec::Hevc)),
            "main.m3u8?videoCodec=hevc&AllowVideoStreamCopy=false&x=1&hevc-profile=main"
        );
        assert_eq!(
            super::extra_variant_url(url, ExtraVariant::Sdr(SdrCodec::H264)),
            "main.m3u8?videoCodec=h264&AllowVideoStreamCopy=false&x=1"
        );
        let lower = ExtraVariant::LowerBitrate {
            video_bitrate: 2_500_000,
            bandwidth: 2_700_000,
        };
        assert_eq!(
            super::extra_variant_url("live.m3u8", lower),
            "live.m3u8?VideoBitrate=2500000"
        );
    }

    #[test]
    fn encoding_keeps_the_safe_set() {
        assert_eq!(super::url_encode("a-._~!$()*,;@"), "a-._~!$()*,;@");
        assert_eq!(
            super::url_encode("a b&c=d+e/f|g:h'é"),
            "a%20b%26c%3Dd%2Be%2Ff%7Cg%3Ah%27%C3%A9"
        );
    }
}
