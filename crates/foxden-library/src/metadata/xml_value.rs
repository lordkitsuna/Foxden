//! `XmlValue`: serde over an element tree as .NET's `XmlSerializer`
//! writes objects (Jellyfin's configuration files, `options.xml`).
//!
//! `XmlSerializer` writes a property as an element named after it, a
//! scalar as the element's text (`true`/`false`, invariant numbers, enum
//! names), a list as a wrapper element holding one element per item
//! (`<string>`, `<MediaPathInfo>`), and a null as a missing element or
//! `xsi:nil="true"`. The target type decides how an element is read, so
//! a list of one item and an object with one property are not confused;
//! only `deserialize_any` (a type that takes anything) has to guess.

use std::fmt;
use std::fmt::Display;
use std::fmt::Formatter;

use serde::Deserializer;
use serde::de;
use serde::de::DeserializeOwned;
use serde::de::DeserializeSeed;
use serde::de::IntoDeserializer;
use serde::de::MapAccess;
use serde::de::SeqAccess;
use serde::de::Visitor;
use serde::de::value::StringDeserializer;
use serde::forward_to_deserialize_any;

use crate::metadata::xml_tree;
use crate::metadata::xml_tree::XmlElement;

/// The item elements `XmlSerializer` writes for lists of primitives.
const PRIMITIVE_ITEMS: [&str; 9] = [
    "string", "int", "long", "short", "boolean", "double", "float", "decimal", "guid",
];

/// Reads `document`'s root element as `T`.
///
/// # Errors
/// The document has no root element, or its contents do not fit `T`.
pub fn from_xml<T: DeserializeOwned>(document: &str) -> Result<T, XmlValueError> {
    let roots = xml_tree::parse_roots(document);
    let root = roots
        .first()
        .ok_or_else(|| XmlValueError("the document has no root element".to_owned()))?;
    T::deserialize(XmlValue::new(root))
}

/// Why a document does not fit the type asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlValueError(pub String);

impl Display for XmlValueError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for XmlValueError {}

impl de::Error for XmlValueError {
    fn custom<T: Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

/// One element, read as whatever the target type asks for.
#[derive(Debug, Clone, Copy)]
pub struct XmlValue<'element> {
    element: &'element XmlElement,
}

impl<'element> XmlValue<'element> {
    /// Wraps `element`.
    #[must_use]
    pub const fn new(element: &'element XmlElement) -> Self {
        Self { element }
    }

    /// `xsi:nil="true"`.
    fn is_nil(self) -> bool {
        self.element
            .attributes
            .iter()
            .any(|attribute| attribute.name.ends_with(":nil") && attribute.value == "true")
    }

    fn text(self) -> String {
        self.element.text()
    }

    fn parse<T: std::str::FromStr>(self, kind: &str) -> Result<T, XmlValueError> {
        let text = self.text();
        text.trim()
            .parse()
            .map_err(|_| XmlValueError(format!("<{}>: {text:?} is not {kind}", self.element.name)))
    }

    fn boolean(self) -> Result<bool, XmlValueError> {
        let text = self.text();
        match text.trim() {
            "true" | "True" | "1" => Ok(true),
            "false" | "False" | "0" => Ok(false),
            _ => Err(XmlValueError(format!(
                "<{}>: {text:?} is not a boolean",
                self.element.name
            ))),
        }
    }
}

impl<'de> Deserializer<'de> for XmlValue<'_> {
    type Error = XmlValueError;

    /// A guess for types that take anything: a nil is a unit; elements
    /// all of one name a list when they are primitives, several, or
    /// objects themselves (else an object of one property); other
    /// elements an object; text a boolean or number when it reads back
    /// the same, else a string.
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.is_nil() {
            return visitor.visit_unit();
        }
        let elements: Vec<&XmlElement> = self.element.elements().collect();
        if let Some(first) = elements.first() {
            let one_name = elements.iter().all(|other| other.name == first.name);
            let list = one_name
                && (PRIMITIVE_ITEMS.contains(&first.name.as_str())
                    || elements.len() > 1
                    || first.elements().next().is_some());
            if list {
                return self.deserialize_seq(visitor);
            }
            return self.deserialize_map(visitor);
        }
        let text = self.text();
        match text.as_str() {
            "true" => return visitor.visit_bool(true),
            "false" => return visitor.visit_bool(false),
            _ => {}
        }
        if let Ok(number) = text.parse::<i64>()
            && number.to_string() == text
        {
            return visitor.visit_i64(number);
        }
        if let Ok(number) = text.parse::<f64>()
            && number.to_string() == text
        {
            return visitor.visit_f64(number);
        }
        visitor.visit_string(text)
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_bool(self.boolean()?)
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_i8(self.parse("an integer")?)
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_i16(self.parse("an integer")?)
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_i32(self.parse("an integer")?)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_i64(self.parse("an integer")?)
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_u8(self.parse("an unsigned integer")?)
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_u16(self.parse("an unsigned integer")?)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_u32(self.parse("an unsigned integer")?)
    }

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_u64(self.parse("an unsigned integer")?)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_f32(self.parse("a number")?)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_f64(self.parse("a number")?)
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_char(self.parse("a character")?)
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_string(self.text())
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_string(self.text())
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.is_nil() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        let items: Vec<&XmlElement> = self.element.elements().collect();
        visitor.visit_seq(ElementSeq {
            items: items.into_iter(),
        })
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _length: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _length: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        let entries: Vec<&XmlElement> = self.element.elements().collect();
        visitor.visit_map(ElementMap {
            entries: entries.into_iter(),
            value: None,
        })
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_map(visitor)
    }

    /// Enums as their variant names (`XmlSerializer` writes unit enums).
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        let text = self.text();
        visitor.visit_enum(text.trim().to_owned().into_deserializer())
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }

    forward_to_deserialize_any! {
        bytes byte_buf identifier
    }
}

/// A list's items: the wrapper element's child elements.
struct ElementSeq<'element> {
    items: std::vec::IntoIter<&'element XmlElement>,
}

impl<'de> SeqAccess<'de> for ElementSeq<'_> {
    type Error = XmlValueError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        match self.items.next() {
            Some(item) => seed.deserialize(XmlValue::new(item)).map(Some),
            None => Ok(None),
        }
    }
}

/// An object's properties: child elements by name.
struct ElementMap<'element> {
    entries: std::vec::IntoIter<&'element XmlElement>,
    value: Option<&'element XmlElement>,
}

impl<'de> MapAccess<'de> for ElementMap<'_> {
    type Error = XmlValueError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        let Some(entry) = self.entries.next() else {
            return Ok(None);
        };
        self.value = Some(entry);
        let key: StringDeserializer<XmlValueError> = entry.name.clone().into_deserializer();
        seed.deserialize(key).map(Some)
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<T::Value, Self::Error> {
        let value = self
            .value
            .take()
            .ok_or_else(|| XmlValueError("a value without its key".to_owned()))?;
        seed.deserialize(XmlValue::new(value))
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Default, PartialEq, Deserialize)]
    #[serde(rename_all = "PascalCase", default)]
    struct Paths {
        path: String,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    enum Mode {
        Always,
        Never,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(rename_all = "PascalCase", default)]
    struct Options {
        enabled: bool,
        count: i32,
        ratio: f64,
        name: String,
        maybe: Option<i32>,
        absent: Option<String>,
        mode: Mode,
        tags: Vec<String>,
        empty: Vec<String>,
        path_infos: Vec<Paths>,
        nothing: Option<Vec<String>>,
    }

    impl Default for Options {
        fn default() -> Self {
            Self {
                enabled: false,
                count: 0,
                ratio: 0.0,
                name: String::new(),
                maybe: Some(7),
                absent: None,
                mode: Mode::Never,
                tags: Vec::new(),
                empty: vec!["default".to_owned()],
                path_infos: Vec::new(),
                nothing: None,
            }
        }
    }

    const DOCUMENT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Options xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Enabled>true</Enabled>
  <Count>42</Count>
  <Ratio>1.5</Ratio>
  <Name>A &amp; B</Name>
  <Maybe xsi:nil="true" />
  <Mode>Always</Mode>
  <Tags>
    <string>one</string>
  </Tags>
  <Empty />
  <PathInfos>
    <MediaPathInfo>
      <Path>/media/movies</Path>
    </MediaPathInfo>
  </PathInfos>
  <Unknown>ignored</Unknown>
</Options>
"#;

    #[test]
    fn xml_serializer_documents_read_by_type() {
        let options: Options = from_xml(DOCUMENT).expect("reads");
        assert_eq!(
            options,
            Options {
                enabled: true,
                count: 42,
                ratio: 1.5,
                name: "A & B".to_owned(),
                maybe: None,
                absent: None,
                mode: Mode::Always,
                tags: vec!["one".to_owned()],
                empty: Vec::new(),
                path_infos: vec![Paths {
                    path: "/media/movies".to_owned(),
                }],
                nothing: None,
            }
        );
    }

    #[test]
    fn untyped_values_are_guessed() {
        let value: serde_json::Value = from_xml(DOCUMENT).expect("reads");
        assert_eq!(value["Enabled"], true);
        assert_eq!(value["Count"], 42);
        assert_eq!(value["Name"], "A & B");
        assert_eq!(value["Maybe"], serde_json::Value::Null);
        assert_eq!(value["Tags"], serde_json::json!(["one"]));
        assert_eq!(value["PathInfos"][0]["Path"], "/media/movies");
    }

    #[test]
    fn mismatches_name_the_element() {
        let error = from_xml::<Options>("<Options><Count>many</Count></Options>")
            .expect_err("not a number");
        assert!(error.0.contains("<Count>"), "{error}");
    }
}
