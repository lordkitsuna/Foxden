//! `FetchFromItunesInfo`: the `iTunMOVI` plist of iTunes-tagged videos
//! (studio, screenwriters, producers, directors).
//!
//! Jellyfin acts on a key's values only when it meets the next key (so
//! the last key never counts) and lets each key replace the people found
//! so far. Here every key counts and the credits add up (ADR 0012); the
//! plist's people still replace any found before it. A malformed document
//! stops the walk and keeps what was read up to there.

use foxden_core::EmbeddedMetadata;
use foxden_core::Person;
use foxden_core::PersonKind;
use foxden_core::dotnet_text;
use foxden_core::ordinal_ignore_case;
use quick_xml::Reader;
use quick_xml::escape;
use quick_xml::events::BytesStart;
use quick_xml::events::Event;

use crate::normalizer::name_split;

/// The XML ended or broke where the walk needed more.
struct Malformed;

/// Applies the plist in `xml` to `metadata`.
pub fn apply(xml: &str, metadata: &mut EmbeddedMetadata) {
    // The DTD is cut off and a declaration put in front, as Jellyfin does.
    let start = ascii_find_ignore_case(xml, "<plist").unwrap_or(0);
    let document = format!("<?xml version=\"1.0\"?>{}", &xml[start..]);
    let mut reader = Reader::from_str(&document);
    let _ = walk_document(&mut reader, metadata);
}

/// The root's children: each `dict` is read, anything else skipped.
fn walk_document(
    reader: &mut Reader<&[u8]>,
    metadata: &mut EmbeddedMetadata,
) -> Result<(), Malformed> {
    let mut declarations = 0;
    loop {
        match next(reader)? {
            Event::Decl(_) => {
                declarations += 1;
                if declarations > 1 {
                    return Err(Malformed);
                }
            }
            Event::DocType(_) => return Err(Malformed),
            Event::Start(_) => break,
            Event::Empty(_) | Event::Eof => return Ok(()),
            _ => {}
        }
    }
    loop {
        match next(reader)? {
            Event::Start(element) if element.name().as_ref() == "dict" => {
                read_dict(reader, metadata)?
            }
            Event::Start(element) => skip(reader, &element)?,
            Event::End(_) | Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// `ReadFromDictNode`: keys with their string and array values.
fn read_dict(reader: &mut Reader<&[u8]>, metadata: &mut EmbeddedMetadata) -> Result<(), Malformed> {
    let mut key: Option<String> = None;
    let mut values = Vec::new();
    let mut credited = Credited::No;
    loop {
        let (element, empty) = match next(reader)? {
            Event::Start(element) => (element, false),
            Event::Empty(element) => (element, true),
            Event::End(_) => {
                if let Some(last) = key.as_deref().filter(|key| !dotnet_text::is_blank(key)) {
                    process_key(last, &values, metadata, &mut credited);
                }
                return Ok(());
            }
            Event::Eof => return Err(Malformed),
            _ => continue,
        };
        let has_key = key
            .as_deref()
            .is_some_and(|key| !dotnet_text::is_blank(key));
        match element.name().as_ref() {
            "key" => {
                if let Some(previous) = key.as_deref().filter(|_| has_key) {
                    process_key(previous, &values, metadata, &mut credited);
                }
                key = Some(if empty {
                    String::new()
                } else {
                    element_text(reader)?
                });
                values.clear();
            }
            "string" if !empty => {
                let value = element_text(reader)?;
                if !dotnet_text::is_blank(&value) {
                    values.push(value);
                }
            }
            "array" if !empty && has_key => read_array(reader, &mut values)?,
            _ if !empty => skip(reader, &element)?,
            _ => {}
        }
    }
}

/// `ReadValueArray`: the string of each `dict` that has a key and string.
fn read_array(reader: &mut Reader<&[u8]>, values: &mut Vec<String>) -> Result<(), Malformed> {
    loop {
        match next(reader)? {
            Event::Start(element) if element.name().as_ref() == "dict" => {
                if let Some(value) = name_value(reader)? {
                    values.push(value);
                }
            }
            Event::Start(element) => skip(reader, &element)?,
            Event::End(_) => return Ok(()),
            Event::Eof => return Err(Malformed),
            _ => {}
        }
    }
}

/// `GetNameValuePair`: the trimmed string when the trimmed key and string
/// are both present.
fn name_value(reader: &mut Reader<&[u8]>) -> Result<Option<String>, Malformed> {
    let mut name = String::new();
    let mut value = String::new();
    loop {
        match next(reader)? {
            Event::Start(element) if element.name().as_ref() == "key" => {
                name = element_text(reader)?.trim().to_owned();
            }
            Event::Start(element) if element.name().as_ref() == "string" => {
                value = element_text(reader)?.trim().to_owned();
            }
            Event::Start(element) => skip(reader, &element)?,
            Event::End(_) => break,
            Event::Eof => return Err(Malformed),
            _ => {}
        }
    }
    Ok((!name.is_empty() && !value.is_empty()).then_some(value))
}

/// Whether this plist has credited anyone yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Credited {
    No,
    Yes,
}

/// `ProcessPairs`: distinct trimmed values; studios for "studio", people
/// for the credit keys, added to those of earlier keys.
fn process_key(
    key: &str,
    values: &[String],
    metadata: &mut EmbeddedMetadata,
    credited: &mut Credited,
) {
    let mut trimmed = Vec::new();
    for value in values {
        trimmed.push(value.trim().to_owned());
    }
    let distinct = name_split::distinct_ignore_case(trimmed);
    let kind = if ordinal_ignore_case::eq(key, "studio") {
        metadata.studios.clone_from(&distinct);
        None
    } else if ordinal_ignore_case::eq(key, "screenwriters") {
        Some(PersonKind::Writer)
    } else if ordinal_ignore_case::eq(key, "producers") {
        Some(PersonKind::Producer)
    } else if ordinal_ignore_case::eq(key, "directors") {
        Some(PersonKind::Director)
    } else {
        None
    };
    let Some(kind) = kind else {
        return;
    };
    if *credited == Credited::No {
        metadata.people.clear();
        *credited = Credited::Yes;
    }
    for name in distinct {
        metadata.people.push(Person::new(name, kind));
    }
}

/// `ReadElementContentAsString` after a start tag: the text up to the end
/// tag; a child element is an error.
fn element_text(reader: &mut Reader<&[u8]>) -> Result<String, Malformed> {
    let mut text = String::new();
    loop {
        match next(reader)? {
            Event::Text(content) => text.push_str(&content.xml10_content()),
            Event::CData(content) => text.push_str(&content.xml10_content()),
            Event::GeneralRef(reference) => {
                if reference.is_char_ref() {
                    text.push(
                        reference
                            .resolve_char_ref()
                            .ok()
                            .flatten()
                            .ok_or(Malformed)?,
                    );
                } else {
                    let name = reference.xml10_content();
                    text.push_str(escape::resolve_xml_entity(&name).ok_or(Malformed)?);
                }
            }
            Event::Comment(_) | Event::PI(_) => {}
            Event::End(_) => return Ok(text),
            _ => return Err(Malformed),
        }
    }
}

fn next<'a>(reader: &mut Reader<&'a [u8]>) -> Result<Event<'a>, Malformed> {
    reader.read_event().map_err(|_| Malformed)
}

/// Skips an element's content up to its end tag.
fn skip(reader: &mut Reader<&[u8]>, element: &BytesStart<'_>) -> Result<(), Malformed> {
    reader
        .read_to_end(element.name())
        .map(|_| ())
        .map_err(|_| Malformed)
}

/// `IndexOf(needle, OrdinalIgnoreCase)` for an ASCII needle.
fn ascii_find_ignore_case(text: &str, needle: &str) -> Option<usize> {
    text.to_ascii_lowercase().find(&needle.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLIST: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>cast</key>\n\t<array>\n\t\t<dict>\n\t\t\t<key>name</key>\n\t\t\t<string>Blender Foundation</string>\n\t\t</dict>\n\t</array>\n\t<key>directors</key>\n\t<array>\n\t\t<dict>\n\t\t\t<key>name</key>\n\t\t\t<string>Sacha Goedegebure</string>\n\t\t</dict>\n\t</array>\n\t<key>studio</key>\n\t<string>Blender Foundation</string>\n</dict>\n</plist>\n";

    fn people(metadata: &EmbeddedMetadata) -> Vec<(&str, PersonKind)> {
        metadata
            .people
            .iter()
            .map(|person| (person.name.as_str(), person.kind))
            .collect()
    }

    #[test]
    fn every_key_counts() {
        let mut metadata = EmbeddedMetadata::default();
        apply(PLIST, &mut metadata);
        assert_eq!(
            people(&metadata),
            [("Sacha Goedegebure", PersonKind::Director)]
        );
        assert_eq!(metadata.studios, ["Blender Foundation"], "the last key too");
    }

    #[test]
    fn credits_add_up() {
        let xml = "<plist><dict><key>directors</key><array><dict><key>name</key><string>D</string></dict></array>\
                   <key>studio</key><string>S &amp; Co</string><key>end</key></dict></plist>";
        let mut metadata = EmbeddedMetadata::default();
        apply(xml, &mut metadata);
        assert_eq!(
            people(&metadata),
            [("D", PersonKind::Director)],
            "kept after studio"
        );
        assert_eq!(metadata.studios, ["S & Co"]);
    }

    #[test]
    fn broken_documents_keep_what_was_read() {
        let mut metadata = EmbeddedMetadata::default();
        apply("<", &mut metadata);
        assert_eq!(metadata, EmbeddedMetadata::default());
        let truncated = "<plist><dict><key>producers</key><string>P</string><key>x</key><string>";
        apply(truncated, &mut metadata);
        assert_eq!(people(&metadata), [("P", PersonKind::Producer)]);
    }
}
