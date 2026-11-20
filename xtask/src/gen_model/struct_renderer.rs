//! One object schema → one Rust struct.

use std::collections::BTreeSet;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use serde_json::Value;

use crate::gen_model::enums;
use crate::gen_model::imports::Import;
use crate::gen_model::imports::Imports;
use crate::gen_model::naming;
use crate::gen_model::schemas;
use crate::gen_model::schemas::Schemas;

/// List properties the server reads with `JsonCommaDelimitedCollection`/
/// `JsonPipeDelimitedCollectionConverterFactory`: a JSON array or one
/// delimited string (schema, property, codec module function).
const DELIMITED: &[(&str, &str, &str)] = &[
    ("ClientCapabilitiesDto", "PlayableMediaTypes", "comma"),
    ("ClientCapabilitiesDto", "SupportedCommands", "comma"),
    ("CreatePlaylistDto", "Ids", "comma"),
    ("GetProgramsDto", "ChannelIds", "comma"),
    ("GetProgramsDto", "SortBy", "comma"),
    ("GetProgramsDto", "SortOrder", "comma"),
    ("GetProgramsDto", "Genres", "pipe"),
    ("GetProgramsDto", "GenreIds", "comma"),
    ("GetProgramsDto", "EnableImageTypes", "comma"),
    ("GetProgramsDto", "Fields", "comma"),
    ("UpdatePlaylistDto", "Ids", "comma"),
];

/// The delimited-list codec of `schema.property`, if it has one.
fn delimited_codec(schema: &str, property: &str) -> Option<&'static str> {
    DELIMITED
        .iter()
        .find(|(owner, name, _)| *owner == schema && *name == property)
        .map(|(_, _, codec)| *codec)
}

/// How the server reads and writes a field's type when it is nullable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    /// `string`: a class; `""` stays `""`.
    Text,
    /// `Guid?`: `""` is an error, the all-zero GUID is written as `null`.
    Guid,
    /// Other value types (dates, numbers, bools, enums): `""` reads as null.
    Value,
    /// Arrays, maps, objects and free-form JSON.
    Other,
}

/// A property's Rust type.
struct FieldType {
    rust: String,
    kind: FieldKind,
}

/// A field whose spec `default` differs from the Rust type's default.
struct FieldDefault {
    field: String,
    expression: String,
}

/// Renders the structs of one spec.
pub struct StructRenderer<'set, 'spec> {
    /// Every schema in the spec (to tell enums from other kinds).
    pub all: &'set Schemas<'spec>,
    /// The object schemas, rendered in the same file.
    pub objects: &'set Schemas<'spec>,
}

impl<'spec> StructRenderer<'_, 'spec> {
    /// Render the struct for schema `name`; fields in `boxed` are boxed.
    pub fn render(
        &self,
        name: &str,
        schema: &Value,
        boxed: &BTreeSet<&str>,
        imports: &mut Imports<'spec>,
    ) -> Result<String> {
        let mut body = String::new();
        let mut fields = Vec::new();
        let mut defaults = Vec::new();
        for (json_name, property) in schemas::properties(schema) {
            let rust_name = naming::snake_case(json_name);
            if fields.contains(&rust_name) {
                bail!("schema {name}: JSON names map to the same Rust field `{rust_name}`");
            }
            let context = format!("{name}.{json_name}");
            let field_type = self.field_type(&context, property, imports)?;
            let mut rust_type = field_type.rust;
            if boxed.contains(json_name) {
                rust_type = format!("Box<{rust_type}>");
            }
            let nullable = schemas::is_nullable(property);
            if nullable {
                rust_type = format!("Option<{rust_type}>");
            }
            let mut attribute = field_attribute(json_name, nullable, field_type.kind);
            if let Some(codec) = delimited_codec(name, json_name) {
                let function = if nullable {
                    format!("{codec}_optional")
                } else {
                    codec.to_owned()
                };
                attribute = attribute.replace(
                    ")]\n",
                    &format!(", deserialize_with = \"crate::manual::delimited::{function}\")]\n"),
                );
            }
            body.push_str(&attribute);
            body.push_str(&format!("    pub {rust_name}: {rust_type},\n"));
            if let Some(expression) = self.default_expression(&context, property)? {
                defaults.push(FieldDefault {
                    field: rust_name.clone(),
                    expression,
                });
            }
            fields.push(rust_name);
        }
        let mut out = String::new();
        push_doc(&mut out, schema);
        if defaults.is_empty() {
            out.push_str("#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]\n");
        } else {
            out.push_str("#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]\n");
        }
        out.push_str("#[serde(default)]\n");
        out.push_str(&format!("pub struct {name} {{\n{body}}}\n"));
        if !defaults.is_empty() {
            out.push_str(&default_impl(name, &fields, &defaults));
        }
        Ok(out)
    }

    /// The Rust type for one property; `context` names it in errors.
    fn field_type(
        &self,
        context: &str,
        property: &Value,
        imports: &mut Imports<'spec>,
    ) -> Result<FieldType> {
        if property.get("$ref").is_some() || property.get("allOf").is_some() {
            let Some(target) = schemas::direct_ref(property) else {
                bail!("{context}: allOf without a single $ref");
            };
            return self.ref_type(context, target, imports);
        }
        let format = property.get("format").and_then(Value::as_str);
        let (rust, kind) = match property.get("type").and_then(Value::as_str) {
            Some("string") => match format {
                Some("date-time") => {
                    imports.add(Import::JfDateTime);
                    ("JfDateTime".to_owned(), FieldKind::Value)
                }
                Some("uuid") => {
                    imports.add(Import::JfGuid);
                    ("JfGuid".to_owned(), FieldKind::Guid)
                }
                _ => ("String".to_owned(), FieldKind::Text),
            },
            Some("integer") => match format {
                Some("int32") => ("i32".to_owned(), FieldKind::Value),
                Some("int64") => ("i64".to_owned(), FieldKind::Value),
                other => bail!("{context}: unsupported integer format {other:?}"),
            },
            Some("number") => match format {
                Some("double") => ("f64".to_owned(), FieldKind::Value),
                Some("float") => ("f32".to_owned(), FieldKind::Value),
                other => bail!("{context}: unsupported number format {other:?}"),
            },
            Some("boolean") => ("bool".to_owned(), FieldKind::Value),
            Some("array") => {
                let items = property
                    .get("items")
                    .with_context(|| format!("{context}: array without items"))?;
                let item = self.field_type(&format!("{context}[]"), items, imports)?;
                (format!("Vec<{}>", item.rust), FieldKind::Other)
            }
            Some("object") => (self.map_type(context, property, imports)?, FieldKind::Other),
            other => bail!("{context}: unsupported property type {other:?}"),
        };
        Ok(FieldType { rust, kind })
    }

    /// An inline object: a `BTreeMap` for typed `additionalProperties`,
    /// otherwise free-form JSON.
    fn map_type(
        &self,
        context: &str,
        property: &Value,
        imports: &mut Imports<'spec>,
    ) -> Result<String> {
        let Some(values) = property
            .get("additionalProperties")
            .filter(|values| values.is_object())
        else {
            imports.add(Import::Value);
            return Ok("Value".to_owned());
        };
        let mut value_type = self
            .field_type(&format!("{context}*"), values, imports)?
            .rust;
        if schemas::is_nullable(values) {
            value_type = format!("Option<{value_type}>");
        }
        imports.add(Import::BTreeMap);
        Ok(format!("BTreeMap<String, {value_type}>"))
    }

    /// The Rust type for a `$ref` target: objects by bare name (same file),
    /// string enums imported from `generated::enums`.
    fn ref_type(
        &self,
        context: &str,
        target: &str,
        imports: &mut Imports<'spec>,
    ) -> Result<FieldType> {
        if self.objects.contains_key(target) {
            return Ok(FieldType {
                rust: target.to_owned(),
                kind: FieldKind::Other,
            });
        }
        let Some((&key, schema)) = self.all.get_key_value(target) else {
            bail!("{context}: $ref to unknown schema {target}");
        };
        if schemas::enum_values(schema).is_none() {
            bail!("{context}: $ref to {target}, which is neither object nor string enum");
        }
        imports.add_enum(key);
        Ok(FieldType {
            rust: target.to_owned(),
            kind: FieldKind::Value,
        })
    }

    /// The Rust expression for a property's spec `default`, or `None` when
    /// there is none or it equals the Rust type's default.
    fn default_expression(&self, context: &str, property: &Value) -> Result<Option<String>> {
        let Some(default) = property.get("default") else {
            return Ok(None);
        };
        let expression = if let Some(target) = schemas::direct_ref(property) {
            let values = self
                .all
                .get(target)
                .and_then(|schema| schemas::enum_values(schema))
                .with_context(|| format!("{context}: default on a non-enum $ref"))?;
            let Some(value) = default.as_str().filter(|value| values.contains(value)) else {
                bail!("{context}: default {default} is not a value of {target}");
            };
            if values.first() == Some(&value) {
                return Ok(None);
            }
            format!("{target}::{}", enums::variant_ident(value))
        } else {
            match default {
                Value::Bool(false) => return Ok(None),
                Value::Bool(true) => "true".to_owned(),
                Value::Number(number) if number.as_i64() == Some(0) => return Ok(None),
                Value::Number(number) if number.is_i64() => number.to_string(),
                Value::String(text) if text.is_empty() => return Ok(None),
                Value::String(text) => format!("{text:?}.to_owned()"),
                other => bail!("{context}: unsupported default {other}"),
            }
        };
        if schemas::is_nullable(property) {
            return Ok(Some(format!("Some({expression})")));
        }
        Ok(Some(expression))
    }
}

/// The `#[serde(...)]` line of one field.
fn field_attribute(json_name: &str, nullable: bool, kind: FieldKind) -> String {
    let mut parts = vec![format!("rename = \"{json_name}\"")];
    if nullable {
        parts.push("skip_serializing_if = \"Option::is_none\"".to_owned());
        match kind {
            FieldKind::Value => parts
                .push("deserialize_with = \"crate::manual::nullable::empty_as_none\"".to_owned()),
            FieldKind::Guid => parts
                .push("serialize_with = \"crate::manual::nullable::nil_guid_as_null\"".to_owned()),
            FieldKind::Text | FieldKind::Other => {}
        }
    }
    format!("    #[serde({})]\n", parts.join(", "))
}

/// `impl Default` listing every field, spec defaults where given.
fn default_impl(name: &str, fields: &[String], defaults: &[FieldDefault]) -> String {
    let mut out =
        format!("\nimpl Default for {name} {{\n    fn default() -> Self {{\n        Self {{\n");
    for field in fields {
        let default = defaults.iter().find(|default| default.field == *field);
        match default {
            Some(default) => {
                out.push_str(&format!("            {field}: {},\n", default.expression))
            }
            None => out.push_str(&format!("            {field}: Default::default(),\n")),
        }
    }
    out.push_str("        }\n    }\n}\n");
    out
}

/// First line of the schema description as a doc comment.
pub fn push_doc(out: &mut String, schema: &Value) {
    if let Some(description) = schema.get("description").and_then(Value::as_str) {
        let first = description.lines().next().unwrap_or("").trim();
        if !first.is_empty() {
            out.push_str(&format!("/// {first}\n"));
        }
    }
}
