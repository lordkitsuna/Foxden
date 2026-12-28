//! oneOf schemas → Rust enums with one newtype variant per alternative.
//!
//! With a `discriminator`, `Deserialize` reads the tag property, parses it as
//! the tag enum of the variant structs and deserializes the whole object as
//! the mapped struct; `Serialize` writes the variant struct, which carries
//! its own tag (a spec `default`). Without a discriminator, the first
//! alternative that deserializes wins.

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use serde_json::Value;

use crate::gen_model::enums;
use crate::gen_model::imports::Import;
use crate::gen_model::imports::Imports;
use crate::gen_model::schemas;
use crate::gen_model::schemas::Schemas;
use crate::gen_model::struct_renderer;

/// One alternative of a oneOf.
struct Variant {
    /// Rust variant name; for a discriminated oneOf also the tag enum
    /// variant.
    ident: String,
    /// The struct (or oneOf enum) it wraps.
    schema: String,
}

/// How a oneOf picks its alternative.
enum Selection {
    /// By the string property `property`, parsed as enum `tag_enum`.
    Discriminator {
        property: String,
        tag_enum: String,
        /// Whether some tag enum values map to no alternative.
        partial: bool,
    },
    /// The first alternative that deserializes.
    FirstMatch,
}

/// Render the enum and its impls for oneOf schema `name`.
pub fn render<'spec>(
    all: &Schemas<'spec>,
    name: &str,
    schema: &Value,
    imports: &mut Imports<'spec>,
) -> Result<String> {
    let (variants, selection) = match schema.get("discriminator") {
        Some(discriminator) => discriminated(all, name, discriminator, imports)?,
        None => (first_match_variants(name, schema)?, Selection::FirstMatch),
    };
    let mut out = String::new();
    struct_renderer::push_doc(&mut out, schema);
    out.push_str("#[derive(Debug, Clone, PartialEq)]\n");
    out.push_str(&format!("pub enum {name} {{\n"));
    for variant in &variants {
        out.push_str(&format!("    {}({}),\n", variant.ident, variant.schema));
    }
    out.push_str("}\n");
    let first = variants.first().context("oneOf without alternatives")?;
    out.push_str(&format!(
        "\nimpl Default for {name} {{\n    fn default() -> Self {{\n        Self::{}({}::default())\n    }}\n}}\n",
        first.ident, first.schema
    ));
    out.push_str(&serialize_impl(name, &variants));
    match selection {
        Selection::Discriminator {
            property,
            tag_enum,
            partial,
        } => {
            imports.add(Import::Tagged);
            out.push_str(&tagged_deserialize_impl(
                name, &variants, &property, &tag_enum, partial,
            ));
        }
        Selection::FirstMatch => {
            imports.add(Import::Value);
            imports.add(Import::Lenient);
            out.push_str(&first_match_deserialize_impl(name, &variants));
        }
    }
    Ok(out)
}

/// Variants and tag enum of a oneOf with a `discriminator` mapping.
fn discriminated<'spec>(
    all: &Schemas<'spec>,
    name: &str,
    discriminator: &Value,
    imports: &mut Imports<'spec>,
) -> Result<(Vec<Variant>, Selection)> {
    let property = discriminator
        .get("propertyName")
        .and_then(Value::as_str)
        .with_context(|| format!("{name}: discriminator without propertyName"))?;
    let mapping = discriminator
        .get("mapping")
        .and_then(Value::as_object)
        .with_context(|| format!("{name}: discriminator without mapping"))?;
    let mut tag_enum: Option<&'spec str> = None;
    let mut variants = Vec::new();
    for (key, reference) in schemas::sorted_entries(mapping) {
        let reference = reference
            .as_str()
            .with_context(|| format!("{name}.{key}: mapping is not a $ref"))?;
        let target = schemas::ref_name(reference);
        let tag_property = all
            .get(target)
            .and_then(|schema| schema.get("properties"))
            .and_then(|properties| properties.get(property))
            .with_context(|| format!("{name}.{key}: {target} has no {property}"))?;
        let this_enum = schemas::direct_ref(tag_property)
            .and_then(|enum_name| all.get_key_value(enum_name))
            .map(|(&enum_name, _)| enum_name)
            .with_context(|| format!("{name}.{key}: {target}.{property} is not an enum"))?;
        if tag_enum.is_some_and(|known| known != this_enum) {
            bail!("{name}: alternatives use different tag enums");
        }
        tag_enum = Some(this_enum);
        variants.push(Variant {
            ident: enums::variant_ident(key),
            schema: target.to_owned(),
        });
    }
    let tag_enum = tag_enum.with_context(|| format!("{name}: empty mapping"))?;
    let values = all
        .get(tag_enum)
        .and_then(|schema| schemas::enum_values(schema))
        .with_context(|| format!("{name}: {tag_enum} is not a string enum"))?;
    for key in mapping.keys() {
        if !values.contains(&key.as_str()) {
            bail!("{name}: mapping key {key} is not a value of {tag_enum}");
        }
    }
    imports.add_enum(tag_enum);
    let selection = Selection::Discriminator {
        property: property.to_owned(),
        tag_enum: tag_enum.to_owned(),
        partial: mapping.len() < values.len(),
    };
    Ok((variants, selection))
}

/// Variants of a oneOf without a discriminator, in spec order. A variant is
/// named after its schema without the oneOf's name as suffix
/// (`InboundWebSocketMessage` in `WebSocketMessage` → `Inbound`).
fn first_match_variants(name: &str, schema: &Value) -> Result<Vec<Variant>> {
    let alternatives = schema
        .get("oneOf")
        .and_then(Value::as_array)
        .with_context(|| format!("{name}: oneOf is not a list"))?;
    let mut variants = Vec::new();
    for alternative in alternatives {
        let target = schemas::direct_ref(alternative)
            .with_context(|| format!("{name}: oneOf alternative is not a $ref"))?;
        let ident = target
            .strip_suffix(name)
            .filter(|prefix| !prefix.is_empty())
            .unwrap_or(target);
        variants.push(Variant {
            ident: ident.to_owned(),
            schema: target.to_owned(),
        });
    }
    Ok(variants)
}

fn serialize_impl(name: &str, variants: &[Variant]) -> String {
    let mut out = format!(
        "\nimpl Serialize for {name} {{\n    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        match self {{\n"
    );
    for variant in variants {
        out.push_str(&format!(
            "            Self::{}(variant) => variant.serialize(serializer),\n",
            variant.ident
        ));
    }
    out.push_str("        }\n    }\n}\n");
    out
}

fn tagged_deserialize_impl(
    name: &str,
    variants: &[Variant],
    property: &str,
    tag_enum: &str,
    partial: bool,
) -> String {
    let mut out = format!(
        "\nimpl<'de> Deserialize<'de> for {name} {{\n    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        let tagged = Tagged::read(deserializer, \"{property}\")?;\n        match tagged.kind::<{tag_enum}, D::Error>()? {{\n"
    );
    for variant in variants {
        let ident = &variant.ident;
        out.push_str(&format!(
            "            {tag_enum}::{ident} => tagged.into_variant().map(Self::{ident}),\n"
        ));
    }
    if partial {
        out.push_str(&format!(
            "            _ => Err(tagged.unexpected(\"{name}\")),\n"
        ));
    }
    out.push_str("        }\n    }\n}\n");
    out
}

fn first_match_deserialize_impl(name: &str, variants: &[Variant]) -> String {
    let mut out = format!(
        "\nimpl<'de> Deserialize<'de> for {name} {{\n    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        use serde::de::Error as _;\n\n        let value = Value::deserialize(deserializer)?;\n"
    );
    for (index, variant) in variants.iter().enumerate() {
        // Every attempt but the last needs its own copy of the value.
        let value = if index + 1 == variants.len() {
            "value"
        } else {
            "value.clone()"
        };
        out.push_str(&format!(
            "        if let Ok(variant) = {}::deserialize(Lenient::new({value})) {{\n            return Ok(Self::{}(variant));\n        }}\n",
            variant.schema, variant.ident
        ));
    }
    out.push_str(&format!(
        "        Err(D::Error::custom(\"{name}: no oneOf alternative matched\"))\n    }}\n}}\n"
    ));
    out
}
