//! `DashManifest`: rustpiped's `/x/dash/{id}.mpd` answer (ADR 0010),
//! read to describe a video's tracks and to list, for the one video and
//! one audio representation a playback uses, what Foxden's relay
//! (`remote_relay` in foxden-api) gives ffmpeg: a `SegmentList`'s
//! initialization and segments with their lengths (which the relay
//! turns into an HLS playlist), or a `BaseURL` read in byte ranges.
//! ffmpeg gets no DASH manifest: jellyfin-ffmpeg builds without
//! libxml2 have no DASH demuxer.
//!
//! The manifest is kept as a plain element tree. Every absolute address
//! in it must be on rustpiped's origin: ffmpeg fetches them through the
//! relay, which reaches that origin only.

use std::borrow::Cow;

use quick_xml::Reader;
use quick_xml::XmlVersion;
use quick_xml::escape;
use quick_xml::events::BytesStart;
use quick_xml::events::Event;

use crate::CodecDetails;
use crate::RustpipedOrigin;
use crate::hls_master;

/// The attributes that hold an address (`SegmentList`'s
/// `Initialization`/`SegmentURL`, `SegmentTemplate`, `RepresentationIndex`).
const ADDRESS_ATTRIBUTES: [&str; 3] = ["sourceURL", "media", "initialization"];

/// A DASH manifest, its addresses checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashManifest {
    root: Element,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Element {
    name: String,
    /// Unescaped values, in document order.
    attributes: Vec<(String, String)>,
    children: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Element(Element),
    /// Unescaped.
    Text(String),
}

/// What a representation carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashTrack {
    Video,
    Audio,
}

/// One representation (one quality of one track), as Jellyfin describes
/// a stream.
#[derive(Debug, Clone, PartialEq)]
pub struct DashRepresentation {
    pub id: String,
    pub track: DashTrack,
    /// As Jellyfin names it (`h264`, `aac`, ...), when known.
    pub codec: Option<String>,
    /// Bits per second.
    pub bandwidth: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f32>,
    pub channels: Option<u32>,
    pub language: Option<String>,
    /// Profile, level and bit depth from the codec string.
    pub details: CodecDetails,
}

impl DashManifest {
    /// Reads `text`, whose absolute addresses must all be on `origin`.
    ///
    /// # Errors
    /// Not XML, not an `MPD`, or an address on another origin.
    pub fn parse(text: &str, origin: &RustpipedOrigin) -> Result<Self, String> {
        let mut reader = Reader::from_str(text);
        let root = loop {
            match reader.read_event().map_err(|error| error.to_string())? {
                Event::Start(start) => break read_element(&mut reader, &start, false)?,
                Event::Empty(start) => break read_element(&mut reader, &start, true)?,
                Event::Eof => return Err("the manifest is empty".to_owned()),
                _ => {}
            }
        };
        if local_name(&root.name) != "MPD" {
            return Err("not a DASH manifest".to_owned());
        }
        check_addresses(&root, origin)?;
        Ok(Self { root })
    }

    /// Every representation, in document order.
    #[must_use]
    pub fn representations(&self) -> Vec<DashRepresentation> {
        let mut found = Vec::new();
        for period in self.root.elements("Period") {
            for set in period.elements("AdaptationSet") {
                for representation in set.elements("Representation") {
                    if let Some(described) = describe(set, representation) {
                        found.push(described);
                    }
                }
            }
        }
        found
    }

    /// Each representation's absolute addresses, in document order (the
    /// numbers `media` gives): its initialization, then its segments, or
    /// its one `BaseURL`. Addresses outside a representation are listed
    /// under the id "".
    #[must_use]
    pub fn addresses(&self) -> Vec<DashAddresses> {
        let mut found: Vec<DashAddresses> = Vec::new();
        visit_addresses(&self.root, "", &mut |representation, address| match found
            .iter_mut()
            .find(|listed| listed.representation == representation)
        {
            Some(listed) => listed.addresses.push(address.to_owned()),
            None => found.push(DashAddresses {
                representation: representation.to_owned(),
                addresses: vec![address.to_owned()],
            }),
        });
        found
    }

    /// How representation `id` is read, its addresses named by their
    /// numbers in `addresses`: a `SegmentList`'s initialization and
    /// segments with their lengths, or a `BaseURL` as one segment as long
    /// as the presentation. None when it is missing or neither.
    #[must_use]
    pub fn media(&self, id: &str) -> Option<DashMedia> {
        let (set, representation) = self.representation(id)?;
        let mut addresses = Vec::new();
        visit_addresses(representation, id, &mut |_, address| {
            addresses.push(address.to_owned());
        });
        let number_of = |address: &str| addresses.iter().position(|known| known == address);
        let is_webm = representation
            .attribute("mimeType")
            .or_else(|| set.attribute("mimeType"))
            .is_some_and(|mime| mime.ends_with("/webm"));
        let list = representation
            .elements("SegmentList")
            .next()
            .or_else(|| set.elements("SegmentList").next());
        if let Some(list) = list {
            let initialization = list
                .elements("Initialization")
                .next()
                .and_then(|initialization| initialization.attribute("sourceURL"))
                .and_then(number_of);
            let numbers: Vec<usize> = list
                .elements("SegmentURL")
                .filter_map(|segment| segment.attribute("media"))
                .filter_map(number_of)
                .collect();
            let lengths = segment_lengths(list, numbers.len())?;
            let segments = numbers
                .into_iter()
                .zip(lengths)
                .map(|(number, seconds)| DashSegment { number, seconds })
                .collect();
            return Some(DashMedia {
                initialization,
                segments,
                is_webm,
            });
        }
        let base = representation.elements("BaseURL").next()?;
        let seconds = self
            .root
            .attribute("mediaPresentationDuration")
            .and_then(duration_seconds)?;
        Some(DashMedia {
            initialization: None,
            segments: vec![DashSegment {
                number: number_of(base.text().trim())?,
                seconds,
            }],
            is_webm,
        })
    }

    /// Representation `id` and its adaptation set.
    fn representation(&self, id: &str) -> Option<(&Element, &Element)> {
        for period in self.root.elements("Period") {
            for set in period.elements("AdaptationSet") {
                for representation in set.elements("Representation") {
                    if representation.attribute("id") == Some(id) {
                        return Some((set, representation));
                    }
                }
            }
        }
        None
    }
}

/// How a representation is read: its initialization, then its
/// segments, each a whole file.
#[derive(Debug, Clone, PartialEq)]
pub struct DashMedia {
    pub initialization: Option<usize>,
    pub segments: Vec<DashSegment>,
    /// WebM (YouTube's VP9 and Opus), else MP4.
    pub is_webm: bool,
}

/// An ISO 8601 duration as DASH writes it (`PT1H2M3.5S`, `P1DT2H`), in
/// seconds; None when it is not one or is not positive.
fn duration_seconds(text: &str) -> Option<f64> {
    let rest = text.trim().strip_prefix('P')?;
    let mut seconds = 0.0;
    let mut number = String::new();
    let mut in_time = false;
    for character in rest.chars() {
        let unit = match character {
            'T' if !in_time && number.is_empty() => {
                in_time = true;
                continue;
            }
            '0'..='9' | '.' => {
                number.push(character);
                continue;
            }
            'D' if !in_time => 86_400.0,
            'H' if in_time => 3_600.0,
            'M' if in_time => 60.0,
            'S' if in_time => 1.0,
            _ => return None,
        };
        seconds += number.parse::<f64>().ok()? * unit;
        number.clear();
    }
    (number.is_empty() && seconds > 0.0).then_some(seconds)
}

/// One segment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DashSegment {
    /// Its address's number (`DashManifest::addresses`).
    pub number: usize,
    pub seconds: f64,
}

/// The lengths of a `SegmentList`'s `count` segments, in seconds: from
/// its `SegmentTimeline` (`S` runs; `r` repeats, -1 to the end), else its
/// `duration`; a timeline shorter than the list goes on with its last
/// length. None without either.
fn segment_lengths(list: &Element, count: usize) -> Option<Vec<f64>> {
    let number = |element: &Element, name: &str| {
        element
            .attribute(name)
            .and_then(|value| value.trim().parse::<f64>().ok())
    };
    let timescale = number(list, "timescale")
        .filter(|timescale| *timescale > 0.0)
        .unwrap_or(1.0);
    let mut lengths = Vec::with_capacity(count);
    if let Some(timeline) = list.elements("SegmentTimeline").next() {
        for run in timeline.elements("S") {
            let length = number(run, "d").filter(|length| *length > 0.0)? / timescale;
            let repeats = number(run, "r").unwrap_or(0.0);
            let times = if repeats < 0.0 {
                count.saturating_sub(lengths.len())
            } else {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "not negative; capped by the list"
                )]
                let repeats = repeats.min(count as f64) as usize;
                repeats + 1
            };
            for _ in 0..times {
                if lengths.len() == count {
                    break;
                }
                lengths.push(length);
            }
        }
    } else {
        let length = number(list, "duration").filter(|length| *length > 0.0)? / timescale;
        lengths.resize(count, length);
    }
    let last = *lengths.last()?;
    lengths.resize(count, last);
    Some(lengths)
}

/// One representation's absolute addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashAddresses {
    pub representation: String,
    pub addresses: Vec<String>,
}

/// Calls `found` with each absolute address under `element`, in
/// document order, and the id of the representation it is in.
fn visit_addresses(element: &Element, representation: &str, found: &mut dyn FnMut(&str, &str)) {
    let representation = if local_name(&element.name) == "Representation" {
        element.attribute("id").unwrap_or_default()
    } else {
        representation
    };
    for (key, value) in &element.attributes {
        if ADDRESS_ATTRIBUTES.contains(&local_name(key)) && is_absolute(value) {
            found(representation, value);
        }
    }
    if local_name(&element.name) == "BaseURL" {
        let text = element.text();
        if is_absolute(text.trim()) {
            found(representation, text.trim());
        }
    }
    for child in &element.children {
        if let Node::Element(child) = child {
            visit_addresses(child, representation, found);
        }
    }
}

impl Element {
    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| local_name(key) == name)
            .map(|(_, value)| value.as_str())
    }

    fn elements<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter_map(move |child| match child {
            Node::Element(element) if local_name(&element.name) == name => Some(element),
            _ => None,
        })
    }

    /// The text directly inside.
    fn text(&self) -> String {
        let mut text = String::new();
        for child in &self.children {
            if let Node::Text(part) = child {
                text.push_str(part);
            }
        }
        text
    }
}

/// The element `start` opens, read up to its end tag.
fn read_element(
    reader: &mut Reader<&[u8]>,
    start: &BytesStart<'_>,
    empty: bool,
) -> Result<Element, String> {
    let mut attributes = Vec::new();
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|error| error.to_string())?;
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|error| error.to_string())?;
        attributes.push((attribute.key.as_ref().to_owned(), value.into_owned()));
    }
    let mut element = Element {
        name: start.name().as_ref().to_owned(),
        attributes,
        children: Vec::new(),
    };
    if empty {
        return Ok(element);
    }
    loop {
        match reader.read_event().map_err(|error| error.to_string())? {
            Event::Start(child) => {
                let child = read_element(reader, &child, false)?;
                element.children.push(Node::Element(child));
            }
            Event::Empty(child) => {
                let child = read_element(reader, &child, true)?;
                element.children.push(Node::Element(child));
            }
            Event::Text(text) => push_text(&mut element, &text.xml10_content()),
            Event::CData(text) => push_text(&mut element, &text.xml10_content()),
            Event::GeneralRef(reference) => {
                let resolved = if reference.is_char_ref() {
                    reference
                        .resolve_char_ref()
                        .ok()
                        .flatten()
                        .map(|character| Cow::Owned(character.to_string()))
                } else {
                    escape::resolve_xml_entity(&reference.xml10_content()).map(Cow::Borrowed)
                };
                let resolved = resolved.ok_or("an unknown entity in the manifest")?;
                push_text(&mut element, &resolved);
            }
            Event::End(_) => return Ok(element),
            Event::Eof => return Err("the manifest ends early".to_owned()),
            Event::Comment(_) | Event::PI(_) | Event::Decl(_) | Event::DocType(_) => {}
        }
    }
}

/// Appends text, keeping whitespace-only runs out of the tree.
fn push_text(element: &mut Element, text: &str) {
    if let Some(Node::Text(last)) = element.children.last_mut() {
        last.push_str(text);
    } else if !text.trim().is_empty() {
        element.children.push(Node::Text(text.to_owned()));
    }
}

/// Every absolute address in `element` and below is on `origin`.
fn check_addresses(element: &Element, origin: &RustpipedOrigin) -> Result<(), String> {
    for (key, value) in &element.attributes {
        if ADDRESS_ATTRIBUTES.contains(&local_name(key)) {
            check_address(value, origin)?;
        }
    }
    if local_name(&element.name) == "BaseURL" {
        check_address(element.text().trim(), origin)?;
    }
    for child in &element.children {
        if let Node::Element(child) = child {
            check_addresses(child, origin)?;
        }
    }
    Ok(())
}

fn check_address(address: &str, origin: &RustpipedOrigin) -> Result<(), String> {
    if is_absolute(address) && !origin.holds(address) {
        return Err("a manifest address is not on rustpiped's address".to_owned());
    }
    Ok(())
}

/// Whether `address` names its own scheme (`https://...`, `data:...`).
fn is_absolute(address: &str) -> bool {
    address.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "+-.".contains(character))
    })
}

fn describe(set: &Element, representation: &Element) -> Option<DashRepresentation> {
    let track = track_of(set, representation)?;
    let either = |name: &str| {
        representation
            .attribute(name)
            .or_else(|| set.attribute(name))
    };
    let number = |name: &str| either(name).and_then(|value| value.trim().parse::<u64>().ok());
    let size = |name: &str| number(name).and_then(|value| u32::try_from(value).ok());
    let channels = representation
        .elements("AudioChannelConfiguration")
        .chain(set.elements("AudioChannelConfiguration"))
        .find_map(|configuration| configuration.attribute("value")?.trim().parse().ok());
    Some(DashRepresentation {
        id: representation.attribute("id")?.to_owned(),
        track,
        codec: either("codecs").and_then(hls_master::codec_name),
        bandwidth: number("bandwidth"),
        width: size("width"),
        height: size("height"),
        frame_rate: either("frameRate").and_then(frame_rate),
        channels,
        language: either("lang").map(str::to_owned),
        details: either("codecs")
            .map(CodecDetails::from_codecs)
            .unwrap_or_default(),
    })
}

/// The track a representation of `set` carries: by `contentType`, else
/// by its MIME type.
fn track_of(set: &Element, representation: &Element) -> Option<DashTrack> {
    let kind = set
        .attribute("contentType")
        .or_else(|| representation.attribute("contentType"))
        .or_else(|| {
            representation
                .attribute("mimeType")
                .or_else(|| set.attribute("mimeType"))
                .and_then(|mime| mime.split('/').next())
        })?;
    match kind {
        "video" => Some(DashTrack::Video),
        "audio" => Some(DashTrack::Audio),
        _ => None,
    }
}

/// `30`, `29.97` or `30000/1001`.
fn frame_rate(value: &str) -> Option<f32> {
    let rate = match value.split_once('/') {
        Some((frames, seconds)) => {
            let frames: f32 = frames.trim().parse().ok()?;
            let seconds: f32 = seconds.trim().parse().ok()?;
            (seconds > 0.0).then(|| frames / seconds)?
        }
        None => value.trim().parse().ok()?,
    };
    (rate.is_finite() && rate > 0.0).then_some(rate)
}

/// The name without its namespace prefix.
fn local_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

#[cfg(test)]
mod tests {
    use super::DashManifest;
    use super::DashMedia;
    use super::DashSegment;
    use super::DashTrack;
    use crate::RustpipedOrigin;

    /// Renard's signed-in shape: a `SegmentList` per representation,
    /// audio listed after video, a webm set beside the mp4 one.
    const SEGMENT_LIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT20S">
<Period>
<AdaptationSet contentType="audio" mimeType="audio/mp4">
<Representation id="140" codecs="mp4a.40.2" bandwidth="130000">
  <AudioChannelConfiguration schemeIdUri="urn:mpeg:dash:23003:3:audio_channel_configuration:2011" value="2"/>
  <SegmentList timescale="1000">
    <Initialization sourceURL="https://tube.example/proxy/sabr/S/140/init?expire=1&amp;qhash=H"/>
    <SegmentTimeline><S t="0" d="10000" r="1"/></SegmentTimeline>
    <SegmentURL media="https://tube.example/proxy/sabr/S/140/1?expire=1&amp;qhash=H"/>
    <SegmentURL media="https://tube.example/proxy/sabr/S/140/2?expire=1&amp;qhash=H"/>
  </SegmentList>
</Representation>
</AdaptationSet>
<AdaptationSet contentType="video" mimeType="video/mp4">
<Representation id="136" codecs="avc1.4d401f" bandwidth="1500000" width="1280" height="720" frameRate="30000/1001">
  <SegmentList timescale="1000">
    <Initialization sourceURL="https://tube.example/proxy/sabr/S/136/init?expire=1&amp;qhash=H"/>
    <SegmentTimeline><S t="0" d="5000"/></SegmentTimeline>
    <SegmentURL media="https://tube.example/proxy/sabr/S/136/1?expire=1&amp;qhash=H"/>
  </SegmentList>
</Representation>
<Representation id="137" codecs="avc1.640028" bandwidth="4000000" width="1920" height="1080" frameRate="30">
  <SegmentList timescale="1000">
    <Initialization sourceURL="https://tube.example/proxy/sabr/S/137/init?expire=1&amp;qhash=H"/>
    <SegmentURL media="https://tube.example/proxy/sabr/S/137/1?expire=1&amp;qhash=H"/>
  </SegmentList>
</Representation>
</AdaptationSet>
<AdaptationSet contentType="video" mimeType="video/webm">
<Representation id="248" codecs="vp9" bandwidth="3000000" width="1920" height="1080">
  <SegmentList timescale="1000">
    <Initialization sourceURL="https://tube.example/proxy/sabr/S/248/init"/>
    <SegmentTimeline><S t="0" d="5000"/></SegmentTimeline>
    <SegmentURL media="https://tube.example/proxy/sabr/S/248/1"/>
  </SegmentList>
</Representation>
</AdaptationSet>
</Period>
</MPD>"#;

    fn origin() -> RustpipedOrigin {
        RustpipedOrigin::from_address("https://tube.example/").expect("origin")
    }

    #[test]
    fn representations_are_described() {
        let manifest = DashManifest::parse(SEGMENT_LIST, &origin()).expect("parses");
        let found = manifest.representations();
        let ids: Vec<&str> = found.iter().map(|found| found.id.as_str()).collect();
        assert_eq!(ids, ["140", "136", "137", "248"]);
        assert_eq!(found[0].track, DashTrack::Audio);
        assert_eq!(found[0].codec.as_deref(), Some("aac"));
        assert_eq!(found[0].channels, Some(2));
        assert_eq!(found[1].track, DashTrack::Video);
        assert_eq!(found[1].codec.as_deref(), Some("h264"));
        assert_eq!(found[1].height, Some(720));
        assert!(
            found[1]
                .frame_rate
                .is_some_and(|rate| (rate - 29.97).abs() < 0.01),
            "a fraction: {:?}",
            found[1].frame_rate
        );
        assert_eq!(found[3].codec.as_deref(), Some("vp9"));
    }

    #[test]
    fn a_segment_list_gives_its_initialization_and_lengths() {
        let manifest = DashManifest::parse(SEGMENT_LIST, &origin()).expect("parses");
        let addresses = manifest.addresses();
        let audio = addresses
            .iter()
            .find(|listed| listed.representation == "140")
            .expect("audio");
        assert_eq!(
            audio.addresses,
            [
                "https://tube.example/proxy/sabr/S/140/init?expire=1&qhash=H",
                "https://tube.example/proxy/sabr/S/140/1?expire=1&qhash=H",
                "https://tube.example/proxy/sabr/S/140/2?expire=1&qhash=H"
            ],
            "unescaped, in order"
        );
        assert_eq!(
            manifest.media("140"),
            Some(DashMedia {
                initialization: Some(0),
                segments: vec![
                    DashSegment {
                        number: 1,
                        seconds: 10.0
                    },
                    DashSegment {
                        number: 2,
                        seconds: 10.0
                    }
                ],
                is_webm: false,
            }),
            "a run of two from the timeline"
        );
        let video = manifest.media("136").expect("the video's list");
        assert_eq!(video.segments.len(), 1, "{video:?}");
        assert!(
            manifest.media("248").is_some_and(|media| media.is_webm),
            "WebM read too"
        );
        assert_eq!(manifest.media("999"), None, "no such representation");
    }

    #[test]
    fn timelines_repeat_to_the_end_and_lists_without_one_take_their_duration() {
        let list = |inner: &str| {
            format!(
                r#"<MPD><Period><AdaptationSet contentType="video"><Representation id="1">
<SegmentList timescale="1000"{inner}<SegmentURL media="https://tube.example/a/1"/>
<SegmentURL media="https://tube.example/a/2"/><SegmentURL media="https://tube.example/a/3"/>
</SegmentList></Representation></AdaptationSet></Period></MPD>"#
            )
        };
        let lengths = |text: &str| {
            let manifest = DashManifest::parse(text, &origin()).expect("parses");
            let media = manifest.media("1").expect("a list");
            media
                .segments
                .iter()
                .map(|segment| segment.seconds)
                .collect()
        };
        let repeated: Vec<f64> = lengths(&list(
            r#"><SegmentTimeline><S t="0" d="5005" r="-1"/></SegmentTimeline>"#,
        ));
        assert_eq!(repeated, [5.005, 5.005, 5.005]);
        let short: Vec<f64> = lengths(&list(
            r#"><SegmentTimeline><S d="4000"/><S d="2000"/></SegmentTimeline>"#,
        ));
        assert_eq!(short, [4.0, 2.0, 2.0], "the last length goes on");
        let fixed: Vec<f64> = lengths(&list(r#" duration="2500">"#));
        assert_eq!(fixed, [2.5, 2.5, 2.5]);
    }

    #[test]
    fn a_base_url_is_one_file() {
        let plain = r#"<MPD type="static" mediaPresentationDuration="PT1M2.5S"><Period><AdaptationSet mimeType="video/mp4">
<Representation id="18" codecs="avc1.42001E, mp4a.40.2" bandwidth="500000">
<BaseURL>https://tube.example/proxy/videoplayback?itag=18&amp;host=h</BaseURL>
<SegmentBase indexRange="0-100"><Initialization range="0-50"/></SegmentBase>
</Representation></AdaptationSet></Period></MPD>"#;
        let manifest = DashManifest::parse(plain, &origin()).expect("parses");
        assert_eq!(
            manifest.addresses()[0].addresses,
            ["https://tube.example/proxy/videoplayback?itag=18&host=h"]
        );
        assert_eq!(
            manifest.media("18"),
            Some(DashMedia {
                initialization: None,
                segments: vec![DashSegment {
                    number: 0,
                    seconds: 62.5
                }],
                is_webm: false,
            }),
            "one segment, as long as the presentation"
        );
    }

    #[test]
    fn durations_are_read_in_seconds() {
        assert_eq!(super::duration_seconds("PT10S"), Some(10.0));
        assert_eq!(super::duration_seconds("PT1H2M3.5S"), Some(3723.5));
        assert_eq!(super::duration_seconds("P1DT1S"), Some(86_401.0));
        assert_eq!(super::duration_seconds("PT0S"), None, "not positive");
        assert_eq!(super::duration_seconds("PT1M2"), None, "no unit");
        assert_eq!(
            super::duration_seconds("P1M"),
            None,
            "months are not a length"
        );
        assert_eq!(super::duration_seconds("10S"), None);
    }

    #[test]
    fn addresses_elsewhere_are_refused() {
        let elsewhere = SEGMENT_LIST.replacen(
            "https://tube.example/proxy/sabr/S/140/1",
            "https://other.example/x",
            1,
        );
        assert!(DashManifest::parse(&elsewhere, &origin()).is_err());
        let base = "<MPD><Period><AdaptationSet><Representation id=\"1\"><BaseURL>file:///etc/passwd</BaseURL></Representation></AdaptationSet></Period></MPD>";
        assert!(DashManifest::parse(base, &origin()).is_err(), "not http");
        assert!(
            DashManifest::parse("<html/>", &origin()).is_err(),
            "not a manifest"
        );
    }
}
