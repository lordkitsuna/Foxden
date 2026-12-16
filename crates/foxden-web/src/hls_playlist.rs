//! HLS playlists as the server writes them (foxden-media `MasterPlaylist`,
//! `HlsVariant`): the master's first variant, and a VOD media playlist's
//! init segment (`#EXT-X-MAP`) and segments with their start times. Only
//! what our MSE loader needs (ADR 0034); addresses are resolved against
//! the playlist's own.

/// One media segment.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    /// Seconds from the start.
    pub start: f64,
    pub duration: f64,
    pub url: String,
}

/// A media playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaPlaylist {
    pub init_url: Option<String>,
    pub segments: Vec<Segment>,
}

impl MediaPlaylist {
    /// Reads `text`, fetched from `url`.
    pub fn parse(text: &str, url: &str) -> Self {
        let mut playlist = Self::default();
        let mut start = 0.0;
        let mut duration = None;
        for line in text.lines().map(str::trim) {
            if let Some(map) = line.strip_prefix("#EXT-X-MAP:") {
                playlist.init_url = attribute(map, "URI").map(|uri| resolve(url, &uri));
            } else if let Some(info) = line.strip_prefix("#EXTINF:") {
                let seconds = info.split(',').next().unwrap_or_default();
                duration = seconds.trim().parse::<f64>().ok();
            } else if !line.is_empty() && !line.starts_with('#') {
                let length = duration.take().unwrap_or(0.0);
                playlist.segments.push(Segment {
                    start,
                    duration: length,
                    url: resolve(url, line),
                });
                start += length;
            }
        }
        playlist
    }

    /// The playlist's length in seconds.
    pub fn duration(&self) -> f64 {
        self.segments
            .last()
            .map_or(0.0, |segment| segment.start + segment.duration)
    }

    /// The segment playing at `seconds` (the last one past the end).
    pub fn index_at(&self, seconds: f64) -> usize {
        let after = self
            .segments
            .partition_point(|segment| segment.start <= seconds);
        after.saturating_sub(1)
    }
}

/// The first variant's address in master playlist `text` from `url`.
pub fn first_variant(text: &str, url: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line.starts_with("#EXT-X-STREAM-INF") {
            let uri = lines.find(|line| !line.is_empty() && !line.starts_with('#'))?;
            return Some(resolve(url, uri));
        }
    }
    None
}

/// `uri` relative to the playlist at `base` (both relative to the page's
/// `<base href>`, or absolute).
pub fn resolve(base: &str, uri: &str) -> String {
    if uri.starts_with('/') || uri.contains("://") {
        return uri.to_owned();
    }
    let path = base.split('?').next().unwrap_or_default();
    match path.rfind('/') {
        Some(slash) => format!("{}{uri}", &path[..=slash]),
        None => uri.to_owned(),
    }
}

/// The value of `name` in an attribute list (`URI="..."`).
fn attribute(list: &str, name: &str) -> Option<String> {
    let start = list.find(&format!("{name}="))? + name.len() + 1;
    let rest = &list[start..];
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().map(str::to_owned),
        None => rest.split(',').next().map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: &str = "#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-TARGETDURATION:3\n\
        #EXT-X-MAP:URI=\"hls1/main/-1.mp4?A=1&runtimeTicks=0\"\n\
        #EXTINF:3.000000, nodesc\nhls1/main/0.mp4?A=1\n\
        #EXTINF:2.500000, nodesc\nhls1/main/1.mp4?A=1\n#EXT-X-ENDLIST\n";

    #[test]
    fn media_playlists_list_their_segments() {
        let playlist = MediaPlaylist::parse(MAIN, "videos/x/main.m3u8?A=1");
        assert_eq!(
            playlist.init_url.as_deref(),
            Some("videos/x/hls1/main/-1.mp4?A=1&runtimeTicks=0")
        );
        assert_eq!(playlist.segments.len(), 2);
        assert_eq!(playlist.segments[1].start, 3.0);
        assert_eq!(playlist.segments[1].url, "videos/x/hls1/main/1.mp4?A=1");
        assert_eq!(playlist.duration(), 5.5);
        assert_eq!(playlist.index_at(0.0), 0);
        assert_eq!(playlist.index_at(3.2), 1);
        assert_eq!(playlist.index_at(99.0), 1, "past the end");
    }

    #[test]
    fn masters_lead_to_their_first_variant() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"mp4a.40.2\"\nmain.m3u8?A=1\n";
        assert_eq!(
            first_variant(master, "videos/x/master.m3u8?A=1").as_deref(),
            Some("videos/x/main.m3u8?A=1")
        );
        assert_eq!(resolve("videos/x/main.m3u8", "/abs/1.mp4"), "/abs/1.mp4");
    }
}
