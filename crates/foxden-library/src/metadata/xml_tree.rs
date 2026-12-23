//! `XmlElement`: NFO files read into a small element tree, tolerantly.
//!
//! NFOs written by media managers are not always well-formed: Sonarr's
//! multi-episode files hold several root elements, and hand-edited files
//! have stray end tags or truncated content. The tree keeps every root,
//! closes elements at an end tag that matches any open one, ignores end
//! tags that match none, and on a syntax error keeps what was read.
//! Elements nested past [`MAX_DEPTH`] are left out (their text goes to
//! the deepest kept one): the tree is walked and dropped recursively, so
//! a file of a million nested tags would otherwise overflow the stack.

use quick_xml::Reader;
use quick_xml::XmlVersion;
use quick_xml::escape;
use quick_xml::events::BytesStart;
use quick_xml::events::Event;

/// The deepest elements kept; NFOs nest a few levels.
const MAX_DEPTH: usize = 32;

/// An element with its attributes and content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlElement {
    pub name: String,
    pub attributes: Vec<XmlAttribute>,
    pub children: Vec<XmlNode>,
}

/// A name and its unescaped value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlAttribute {
    pub name: String,
    pub value: String,
}

/// Element content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlNode {
    Element(XmlElement),
    Text(String),
}

impl XmlElement {
    /// The value of attribute `name`.
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value.as_str())
    }

    /// `ReadElementContentAsString`: the element's own text (text inside
    /// child elements, which .NET would reject, is left out).
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for child in &self.children {
            if let XmlNode::Text(part) = child {
                text.push_str(part);
            }
        }
        text
    }

    /// `ReadNormalizedString`: the text, trimmed.
    #[must_use]
    pub fn trimmed_text(&self) -> String {
        self.text().trim().to_owned()
    }

    /// The child elements in document order.
    pub fn elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.children.iter().filter_map(|child| match child {
            XmlNode::Element(element) => Some(element),
            XmlNode::Text(_) => None,
        })
    }

    /// `ReadToDescendant`: the first element named `name` below this one,
    /// in document order.
    #[must_use]
    pub fn descendant(&self, name: &str) -> Option<&XmlElement> {
        for child in self.elements() {
            if child.name == name {
                return Some(child);
            }
            if let Some(found) = child.descendant(name) {
                return Some(found);
            }
        }
        None
    }
}

/// The root elements of `document`, in order.
#[must_use]
pub fn parse_roots(document: &str) -> Vec<XmlElement> {
    let document = document.strip_prefix('\u{feff}').unwrap_or(document);
    let mut reader = Reader::from_str(document);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    let mut roots = Vec::new();
    let mut open: Vec<XmlElement> = Vec::new();
    // Elements opened past `MAX_DEPTH`: their end tags close them, not an
    // open ancestor of the same name.
    let mut skipped = 0_usize;
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(start) if open.len() < MAX_DEPTH => open.push(element(&start)),
            Event::Start(_) => skipped += 1,
            Event::Empty(start) if open.len() < MAX_DEPTH => {
                attach(&mut roots, &mut open, element(&start));
            }
            Event::Empty(_) => {}
            Event::End(_) if skipped > 0 => skipped -= 1,
            Event::End(end) => {
                let name = end.name().as_ref().to_owned();
                if let Some(depth) = open.iter().rposition(|element| element.name == name) {
                    while open.len() > depth {
                        close(&mut roots, &mut open);
                    }
                }
            }
            Event::Text(text) => push_text(&mut open, &text.xml10_content()),
            Event::CData(text) => push_text(&mut open, &text.xml10_content()),
            Event::GeneralRef(reference) => {
                let name = reference.xml10_content();
                let resolved = if reference.is_char_ref() {
                    reference
                        .resolve_char_ref()
                        .ok()
                        .flatten()
                        .map(String::from)
                } else {
                    escape::resolve_xml_entity(&name).map(str::to_owned)
                };
                push_text(&mut open, &resolved.unwrap_or_else(|| format!("&{name};")));
            }
            Event::Eof => break,
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {}
        }
    }
    while !open.is_empty() {
        close(&mut roots, &mut open);
    }
    roots
}

fn element(start: &BytesStart<'_>) -> XmlElement {
    let mut attributes = Vec::new();
    for attribute in start.attributes().with_checks(false).flatten() {
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_or_else(|_| attribute.value.to_string(), |value| value.into_owned());
        attributes.push(XmlAttribute {
            name: attribute.key.as_ref().to_owned(),
            value,
        });
    }
    XmlElement {
        name: start.name().as_ref().to_owned(),
        attributes,
        children: Vec::new(),
    }
}

/// Text inside the innermost open element; text outside any is dropped.
fn push_text(open: &mut [XmlElement], text: &str) {
    if let Some(parent) = open.last_mut() {
        match parent.children.last_mut() {
            Some(XmlNode::Text(previous)) => previous.push_str(text),
            _ => parent.children.push(XmlNode::Text(text.to_owned())),
        }
    }
}

fn close(roots: &mut Vec<XmlElement>, open: &mut Vec<XmlElement>) {
    if let Some(finished) = open.pop() {
        attach(roots, open, finished);
    }
}

fn attach(roots: &mut Vec<XmlElement>, open: &mut [XmlElement], finished: XmlElement) {
    match open.last_mut() {
        Some(parent) => parent.children.push(XmlNode::Element(finished)),
        None => roots.push(finished),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_roots_and_entities() {
        let roots =
            parse_roots("<?xml version=\"1.0\"?><a x=\"1&amp;2\">T &amp; J</a>\n<a><b>c</b></a>");
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0].attribute("x"), Some("1&2"));
        assert_eq!(roots[0].text(), "T & J");
        assert_eq!(
            roots[1].descendant("b").map(XmlElement::text).as_deref(),
            Some("c")
        );
    }

    #[test]
    fn tolerates_broken_documents() {
        let roots = parse_roots("<a><b>one</c></b><d>two");
        assert_eq!(roots.len(), 1, "everything closed at the end");
        let names: Vec<&str> = roots[0]
            .elements()
            .map(|element| element.name.as_str())
            .collect();
        assert_eq!(names, ["b", "d"]);
        assert_eq!(
            roots[0]
                .descendant("d")
                .map(XmlElement::trimmed_text)
                .as_deref(),
            Some("two")
        );
    }

    #[test]
    fn deep_nesting_is_cut() {
        let depth = 1_000_000;
        let document = format!("{}x{}", "<a>".repeat(depth), "</a>".repeat(depth));
        let roots = parse_roots(&document);
        let mut deepest = &roots[0];
        let mut levels = 1;
        while let Some(child) = deepest.elements().next() {
            deepest = child;
            levels += 1;
        }
        assert_eq!(levels, MAX_DEPTH);
        assert_eq!(deepest.text(), "x", "the text goes to the deepest kept");
        assert!(roots[0].descendant("b").is_none());
    }

    #[test]
    fn a_cut_element_closes_only_itself() {
        // The kept levels, an `<a>` past them, then a sibling of the
        // deepest kept one.
        let document = format!(
            "{}<a>cut</a></a><c/>{}<d/>",
            "<a>".repeat(MAX_DEPTH),
            "</a>".repeat(MAX_DEPTH - 1)
        );
        let roots = parse_roots(&document);
        assert_eq!(roots.len(), 2, "the root, then d");
        let mut current = &roots[0];
        let mut level = 1;
        while !current.elements().any(|child| child.name == "c") {
            current = current
                .elements()
                .find(|child| child.name == "a")
                .expect("c is below");
            level += 1;
        }
        assert_eq!(level, MAX_DEPTH - 1, "c is the deepest a's sibling");
    }
}
