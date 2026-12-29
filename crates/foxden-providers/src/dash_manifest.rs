//! `DashManifest`: rustpiped's `/x/dash/{id}.mpd` answer (ADR 0010),
//! read to describe a video's tracks, cut down to the one video and one
//! audio representation a playback uses, and written again with its
//! addresses moved onto Foxden's relay (`remote_relay` in foxden-api).
//!
//! The manifest is kept as a plain element tree, so parts this module
//! does not know (Renard's two shapes: a `SegmentList` of signed
//! addresses, or a `BaseURL` read in byte ranges) pass through as they
//! came. Every absolute address in it must be on rustpiped's origin:
//! ffmpeg fetches them through the relay, which reaches that origin
//! only.

use std::borrow::Cow;
use std::fmt::Write as _;

use quick_xml::Reader;
use quick_xml::XmlVersion;
use quick_xml::escape;
use quick_xml::events::BytesStart;
use quick_xml::events::Event;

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

    /// Keeps only the representations named in `ids`; adaptation sets
    /// left empty go, and those with video come first in their period
    /// (so ffmpeg numbers the video stream 0 and the audio 1).
    pub fn keep(&mut self, ids: &[&str]) {
        for period in self.root.elements_mut("Period") {
            let mut video = Vec::new();
            let mut others = Vec::new();
            for node in period.children.drain(..) {
                let Node::Element(mut set) = node else {
                    others.push(node);
                    continue;
                };
                if local_name(&set.name) != "AdaptationSet" {
                    others.push(Node::Element(set));
                    continue;
                }
                set.children.retain(|child| match child {
                    Node::Element(element) if local_name(&element.name) == "Representation" => {
                        element.attribute("id").is_some_and(|id| ids.contains(&id))
                    }
                    _ => true,
                });
                let kept: Vec<&Element> = set.elements("Representation").collect();
                let Some(first) = kept.first() else {
                    continue;
                };
                let is_video = track_of(&set, first) == Some(DashTrack::Video);
                if is_video {
                    video.push(Node::Element(set));
                } else {
                    others.push(Node::Element(set));
                }
            }
            period.children = video;
            period.children.append(&mut others);
        }
    }

    /// Each representation's absolute addresses, in document order
    /// (the order `to_xml` numbers them in): its initialization, then
    /// its segments, or its one `BaseURL`. Addresses outside a
    /// representation are listed under the id "".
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

    /// The manifest as XML, each absolute address replaced by what
    /// `relay` makes of its representation's id and its number there
    /// (as `addresses` lists them); relative ones are kept.
    #[must_use]
    pub fn to_xml(&self, relay: &dyn Fn(&str, usize) -> String) -> String {
        let mut text = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let mut counts = Vec::new();
        write_element(&mut text, &self.root, "", &mut counts, relay);
        text
    }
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

/// The next number of `representation`'s addresses.
fn next_number(counts: &mut Vec<(String, usize)>, representation: &str) -> usize {
    if let Some((_, count)) = counts.iter_mut().find(|(id, _)| id == representation) {
        let number = *count;
        *count += 1;
        return number;
    }
    counts.push((representation.to_owned(), 1));
    0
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

    fn elements_mut<'a>(&'a mut self, name: &'a str) -> impl Iterator<Item = &'a mut Self> {
        self.children
            .iter_mut()
            .filter_map(move |child| match child {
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

fn write_element(
    text: &mut String,
    element: &Element,
    representation: &str,
    counts: &mut Vec<(String, usize)>,
    relay: &dyn Fn(&str, usize) -> String,
) {
    let representation = if local_name(&element.name) == "Representation" {
        element.attribute("id").unwrap_or_default()
    } else {
        representation
    };
    text.push('<');
    text.push_str(&element.name);
    for (key, value) in &element.attributes {
        let value = if ADDRESS_ATTRIBUTES.contains(&local_name(key)) && is_absolute(value) {
            Cow::Owned(relay(representation, next_number(counts, representation)))
        } else {
            Cow::Borrowed(value.as_str())
        };
        let _ = write!(text, " {key}=\"{}\"", escape::escape(value.as_ref()));
    }
    if element.children.is_empty() {
        text.push_str("/>");
        return;
    }
    text.push('>');
    let is_address = local_name(&element.name) == "BaseURL";
    for child in &element.children {
        match child {
            Node::Element(child) => write_element(text, child, representation, counts, relay),
            Node::Text(part) if is_address && is_absolute(part.trim()) => {
                let address = relay(representation, next_number(counts, representation));
                text.push_str(&escape::escape(address));
            }
            Node::Text(part) => text.push_str(&escape::escape(part.as_str())),
        }
    }
    let _ = write!(text, "</{}>", element.name);
}

#[cfg(test)]
mod tests {
    use super::DashManifest;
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
<Representation id="248" codecs="vp9" bandwidth="3000000" width="1920" height="1080"/>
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
    fn kept_representations_come_video_first_on_the_relay() {
        let mut manifest = DashManifest::parse(SEGMENT_LIST, &origin()).expect("parses");
        manifest.keep(&["137", "140"]);
        let ids: Vec<String> = manifest
            .representations()
            .into_iter()
            .map(|found| found.id)
            .collect();
        assert_eq!(ids, ["137", "140"], "video first, the rest gone");
        let addresses = manifest.addresses();
        assert_eq!(addresses.len(), 2, "{addresses:?}");
        assert_eq!(addresses[0].representation, "137");
        assert_eq!(
            addresses[0].addresses,
            [
                "https://tube.example/proxy/sabr/S/137/init?expire=1&qhash=H",
                "https://tube.example/proxy/sabr/S/137/1?expire=1&qhash=H"
            ],
            "unescaped, in order"
        );
        assert_eq!(addresses[1].addresses.len(), 3, "audio: init and two");
        let relay = |representation: &str, number: usize| {
            format!("http://relay/T/{representation}/{number}?a&b")
        };
        let text = manifest.to_xml(&relay);
        assert!(
            !text.contains("tube.example"),
            "every address moved: {text}"
        );
        assert!(
            text.contains(r#"<SegmentURL media="http://relay/T/137/1?a&amp;b"/>"#),
            "numbered and escaped: {text}"
        );
        assert!(
            text.contains(r#"<SegmentURL media="http://relay/T/140/2?a&amp;b"/>"#),
            "{text}"
        );
        assert!(
            text.contains(r#"<S t="0" d="10000" r="1"/>"#),
            "the rest kept: {text}"
        );
        let again = DashManifest::parse(
            &text,
            &RustpipedOrigin::from_address("http://relay/").expect("origin"),
        )
        .expect("reads back");
        assert_eq!(again.representations().len(), 2);
    }

    #[test]
    fn base_urls_move_too() {
        let plain = r#"<MPD type="static"><Period><AdaptationSet mimeType="video/mp4">
<Representation id="18" codecs="avc1.42001E, mp4a.40.2" bandwidth="500000">
<BaseURL>https://tube.example/proxy/videoplayback?itag=18&amp;host=h</BaseURL>
<SegmentBase indexRange="0-100"><Initialization range="0-50"/></SegmentBase>
</Representation></AdaptationSet></Period></MPD>"#;
        let manifest = DashManifest::parse(plain, &origin()).expect("parses");
        assert_eq!(
            manifest.addresses()[0].addresses,
            ["https://tube.example/proxy/videoplayback?itag=18&host=h"]
        );
        let text = manifest.to_xml(&|representation: &str, number: usize| {
            format!("http://relay/T/{representation}/{number}")
        });
        assert!(
            text.contains("<BaseURL>http://relay/T/18/0</BaseURL>"),
            "{text}"
        );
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
