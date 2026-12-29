//! `HlsMaster`: the parts of an HLS master playlist (RFC 8216 section
//! 4.3.4) playback needs from rustpiped's `/x/hls` answers: each
//! variant's playlist, size, bandwidth and codecs, and the audio
//! renditions a variant points to. A media playlist (no variants) is
//! one variant of unknown size.
//!
//! Every playlist address must be on rustpiped's own origin: ffmpeg and
//! the clients fetch them, so a master naming another host would send
//! them there (ADR 0010: rustpiped proxies everything). The segments
//! inside the variants are ffmpeg's to fetch and are not checked here.

use reqwest::Url;

use crate::RustpipedOrigin;

/// A master playlist, its addresses resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct HlsMaster {
    /// The variants (`EXT-X-STREAM-INF`), as listed.
    pub variants: Vec<HlsVariant>,
    /// The audio renditions (`EXT-X-MEDIA` of type `AUDIO` with a URI).
    pub audio: Vec<HlsAudio>,
}

/// One variant: a playlist of one quality.
#[derive(Debug, Clone, PartialEq)]
pub struct HlsVariant {
    pub playlist: Url,
    /// Peak bits per second (`BANDWIDTH`).
    pub bandwidth: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f32>,
    /// The codecs, as Jellyfin names them (`h264`, `aac`, ...).
    pub codecs: Vec<String>,
    /// The audio group its sound comes from, when separate.
    pub audio_group: Option<String>,
}

/// One audio rendition.
#[derive(Debug, Clone, PartialEq)]
pub struct HlsAudio {
    pub playlist: Url,
    pub group: String,
    pub name: Option<String>,
    pub language: Option<String>,
    pub channels: Option<u32>,
    pub is_default: bool,
}

impl HlsMaster {
    /// Reads `text`, fetched from `address` (which relative URIs are
    /// resolved against), which with every address it names must be on
    /// `origin`, rustpiped's.
    ///
    /// # Errors
    /// Not a playlist (no `#EXTM3U` first), `address` elsewhere than
    /// `origin`, or a URI that cannot be resolved, is not HTTP(S) or is
    /// on another origin.
    pub fn parse(text: &str, address: &Url, origin: &RustpipedOrigin) -> Result<Self, String> {
        if !origin.holds(address.as_str()) {
            return Err("the playlist is not on rustpiped's address".to_owned());
        }
        let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        if lines.next() != Some("#EXTM3U") {
            return Err("not an HLS playlist".to_owned());
        }
        // HTTP(S) on rustpiped's origin only: the addresses go to ffmpeg
        // and the clients.
        let resolve = |uri: &str| {
            let resolved = address
                .join(uri)
                .map_err(|error| format!("playlist address {uri}: {error}"))?;
            if !matches!(resolved.scheme(), "http" | "https") {
                return Err(format!("playlist address {uri}: not HTTP"));
            }
            if !origin.holds(resolved.as_str()) {
                return Err(format!(
                    "playlist address {uri}: not on rustpiped's address"
                ));
            }
            Ok(resolved)
        };
        let mut master = Self {
            variants: Vec::new(),
            audio: Vec::new(),
        };
        let mut pending: Option<Vec<(String, String)>> = None;
        let mut is_media_playlist = false;
        for line in lines {
            if let Some(attributes) = line.strip_prefix("#EXT-X-STREAM-INF:") {
                pending = Some(attribute_list(attributes));
            } else if let Some(attributes) = line.strip_prefix("#EXT-X-MEDIA:") {
                let attributes = attribute_list(attributes);
                if value(&attributes, "TYPE") == Some("AUDIO")
                    && let Some(uri) = value(&attributes, "URI")
                {
                    master.audio.push(HlsAudio {
                        playlist: resolve(uri)?,
                        group: value(&attributes, "GROUP-ID")
                            .unwrap_or_default()
                            .to_owned(),
                        name: value(&attributes, "NAME").map(str::to_owned),
                        language: value(&attributes, "LANGUAGE").map(str::to_owned),
                        channels: value(&attributes, "CHANNELS")
                            .and_then(|channels| channels.split('/').next())
                            .and_then(|channels| channels.parse().ok()),
                        is_default: value(&attributes, "DEFAULT") == Some("YES"),
                    });
                }
            } else if line.starts_with("#EXTINF:") || line.starts_with("#EXT-X-TARGETDURATION:") {
                is_media_playlist = true;
            } else if !line.starts_with('#')
                && let Some(attributes) = pending.take()
            {
                master.variants.push(variant(resolve(line)?, &attributes));
            }
        }
        if master.variants.is_empty() && is_media_playlist {
            master.variants.push(HlsVariant {
                playlist: address.clone(),
                bandwidth: None,
                width: None,
                height: None,
                frame_rate: None,
                codecs: Vec::new(),
                audio_group: None,
            });
        }
        Ok(master)
    }

    /// The audio rendition of `group` to play: its default, else its
    /// first.
    #[must_use]
    pub fn audio_of(&self, group: &str) -> Option<&HlsAudio> {
        let mut of_group = self.audio.iter().filter(|audio| audio.group == group);
        let first = of_group.clone().next();
        of_group.find(|audio| audio.is_default).or(first)
    }
}

impl HlsVariant {
    /// Whether it has pictures: a size, or a video codec.
    #[must_use]
    pub fn has_video(&self) -> bool {
        self.height.is_some() || self.codecs.iter().any(|codec| is_video_codec(codec))
    }

    /// Its video codec, when the playlist names one.
    #[must_use]
    pub fn video_codec(&self) -> Option<&str> {
        self.codecs
            .iter()
            .map(String::as_str)
            .find(|codec| is_video_codec(codec))
    }

    /// Its audio codec, when the playlist names one.
    #[must_use]
    pub fn audio_codec(&self) -> Option<&str> {
        self.codecs
            .iter()
            .map(String::as_str)
            .find(|codec| !is_video_codec(codec))
    }
}

fn variant(playlist: Url, attributes: &[(String, String)]) -> HlsVariant {
    let (width, height) = value(attributes, "RESOLUTION")
        .and_then(|resolution| resolution.split_once('x'))
        .map_or((None, None), |(width, height)| {
            (width.parse().ok(), height.parse().ok())
        });
    HlsVariant {
        playlist,
        bandwidth: value(attributes, "BANDWIDTH").and_then(|bandwidth| bandwidth.parse().ok()),
        width,
        height,
        frame_rate: value(attributes, "FRAME-RATE").and_then(|rate| rate.parse().ok()),
        codecs: value(attributes, "CODECS")
            .map(|codecs| codecs.split(',').filter_map(codec_name).collect())
            .unwrap_or_default(),
        audio_group: value(attributes, "AUDIO").map(str::to_owned),
    }
}

/// An RFC 6381 codec (`avc1.64001f`) as Jellyfin names it, when known.
pub(crate) fn codec_name(codec: &str) -> Option<String> {
    let codec = codec.trim();
    let family = codec
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = match family.as_str() {
        "avc1" | "avc3" => "h264",
        "hvc1" | "hev1" => "hevc",
        "av01" => "av1",
        "vp09" | "vp9" => "vp9",
        "mp4a" if codec.ends_with(".34") => "mp3",
        "mp4a" => "aac",
        "opus" => "opus",
        "ac-3" => "ac3",
        "ec-3" => "eac3",
        "flac" => "flac",
        _ => return None,
    };
    Some(name.to_owned())
}

fn is_video_codec(codec: &str) -> bool {
    matches!(codec, "h264" | "hevc" | "av1" | "vp9")
}

fn value<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// An attribute list (`A=1,B="x,y"`): names and values, quotes removed.
fn attribute_list(text: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut rest = text;
    while let Some((name, after)) = rest.split_once('=') {
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            let end = quoted.find('"').unwrap_or(quoted.len());
            let next = quoted.get(end + 1..).unwrap_or_default();
            (&quoted[..end], next.strip_prefix(',').unwrap_or(next))
        } else {
            after.split_once(',').unwrap_or((after, ""))
        };
        attributes.push((name.trim().to_owned(), value.to_owned()));
        rest = next;
    }
    attributes
}

#[cfg(test)]
mod tests {
    use reqwest::Url;

    use super::HlsMaster;
    use crate::RustpipedOrigin;

    fn address() -> Url {
        Url::parse("https://tube.example/x/hls/abc.m3u8?maxHeight=720").expect("url")
    }

    fn origin() -> RustpipedOrigin {
        RustpipedOrigin::from_address("https://tube.example").expect("an address")
    }

    #[test]
    fn variants_and_audio_group() {
        let text = "#EXTM3U\n\
            #EXT-X-VERSION:7\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"English\",LANGUAGE=\"en\",DEFAULT=YES,CHANNELS=\"2\",URI=\"audio/en.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"Other\",URI=\"audio/o.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,FRAME-RATE=30.000,CODECS=\"avc1.64001f,mp4a.40.2\",AUDIO=\"aud\"\n\
            /x/hls/v/720.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=640x360,CODECS=\"avc1.4d401e\",AUDIO=\"aud\"\n\
            360.m3u8\n";
        let master = HlsMaster::parse(text, &address(), &origin()).expect("parses");
        assert_eq!(master.variants.len(), 2, "two variants");
        let first = &master.variants[0];
        assert_eq!(
            first.playlist.as_str(),
            "https://tube.example/x/hls/v/720.m3u8",
            "absolute path"
        );
        assert_eq!(
            (first.width, first.height),
            (Some(1280), Some(720)),
            "resolution"
        );
        assert_eq!(first.bandwidth, Some(2_500_000), "bandwidth");
        assert_eq!(first.frame_rate, Some(30.0), "frame rate");
        assert_eq!(
            first.codecs,
            ["h264", "aac"],
            "codecs, quoted commas kept together"
        );
        assert_eq!(first.video_codec(), Some("h264"), "video codec");
        assert_eq!(first.audio_group.as_deref(), Some("aud"), "audio group");
        assert_eq!(
            master.variants[1].playlist.as_str(),
            "https://tube.example/x/hls/360.m3u8",
            "relative to the master's address"
        );
        let audio = master.audio_of("aud").expect("audio");
        assert_eq!(
            audio.name.as_deref(),
            Some("English"),
            "the default rendition"
        );
        assert_eq!(audio.channels, Some(2), "channels");
        assert_eq!(audio.language.as_deref(), Some("en"), "language");
    }

    #[test]
    fn a_media_playlist_is_one_variant() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6.0,\nsegment0.ts\n";
        let master = HlsMaster::parse(text, &address(), &origin()).expect("parses");
        assert_eq!(master.variants.len(), 1, "itself");
        assert_eq!(master.variants[0].playlist, address(), "its own address");
        assert!(!master.variants[0].has_video(), "of unknown content");
    }

    #[test]
    fn addresses_are_http_only() {
        let text = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nfile:///etc/passwd\n";
        assert!(
            HlsMaster::parse(text, &address(), &origin()).is_err(),
            "file refused"
        );
        let audio = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"ftp://x/a.m3u8\"\n";
        assert!(
            HlsMaster::parse(audio, &address(), &origin()).is_err(),
            "ftp refused"
        );
    }

    #[test]
    fn addresses_stay_on_rustpipeds_origin() {
        for uri in [
            "https://elsewhere.example/v.m3u8",
            "http://tube.example/v.m3u8",
            "https://tube.example:8443/v.m3u8",
            "//elsewhere.example/v.m3u8",
        ] {
            let variant = format!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n{uri}\n");
            assert!(
                HlsMaster::parse(&variant, &address(), &origin()).is_err(),
                "variant {uri} refused"
            );
            let audio = format!("#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"{uri}\"\n");
            assert!(
                HlsMaster::parse(&audio, &address(), &origin()).is_err(),
                "audio {uri} refused"
            );
        }
        let own = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nhttps://tube.example/proxy/v.m3u8\n";
        assert!(
            HlsMaster::parse(own, &address(), &origin()).is_ok(),
            "an absolute address on the origin"
        );
        let moved = Url::parse("https://elsewhere.example/x/hls/abc.m3u8").expect("url");
        let relative = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n360.m3u8\n";
        assert!(
            HlsMaster::parse(relative, &moved, &origin()).is_err(),
            "a master answered from elsewhere is refused"
        );
    }

    #[test]
    fn not_a_playlist() {
        assert!(
            HlsMaster::parse("{\"error\":\"no\"}", &address(), &origin()).is_err(),
            "JSON refused"
        );
    }
}
