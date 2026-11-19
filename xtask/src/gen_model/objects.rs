//! Object schemas → Rust structs.
//!
//! Every `type: object` schema becomes a struct, except the oneOf schemas,
//! which are `serde_json::Value` placeholders until P1.5. A field whose
//! direct reference (`$ref` or single `allOf` ref, not array items or map
//! values) points back into its own strongly connected component is boxed.
//! Referenced enums are imported by bare name from `generated::enums`;
//! referenced objects live in the same file.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use serde_json::Value;

use crate::gen_model::graph;
use crate::gen_model::graph::Graph;
use crate::gen_model::naming;

/// The schemas of a spec by name.
type Schemas<'a> = BTreeMap<&'a str, &'a Value>;

/// The generated `objects.rs` plus what the generator decided.
#[derive(Debug)]
pub struct Rendered {
    /// File content.
    pub text: String,
    /// Number of structs generated.
    pub structs: usize,
    /// oneOf schemas rendered as `serde_json::Value` placeholders.
    pub placeholders: Vec<String>,
    /// Boxed fields as `Schema.Field`.
    pub boxed: Vec<String>,
}

/// What one struct needs from the file header.
#[derive(Default)]
struct Uses<'spec> {
    /// Enum schemas referenced by name.
    enums: BTreeSet<&'spec str>,
    date_time: bool,
    guid: bool,
    map: bool,
}

/// All schemas, and the subset that are object schemas (`type: object`).
fn schemas(spec: &Value) -> Result<(Schemas<'_>, Schemas<'_>)> {
    let all: Schemas<'_> = spec
        .get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .context("missing components.schemas")?
        .iter()
        .map(|(name, schema)| (name.as_str(), schema))
        .collect();
    let mut objects = Schemas::new();
    for (&name, &schema) in &all {
        if schema.get("type").and_then(Value::as_str) == Some("object") {
            objects.insert(name, schema);
        }
    }
    Ok((all, objects))
}

/// The schema name referenced by an OpenAPI `$ref` value.
fn ref_name(reference: &str) -> &str {
    reference
        .strip_prefix("#/components/schemas/")
        .unwrap_or(reference)
}

/// The schema a property references directly (`$ref` or single `allOf`).
fn direct_ref(property: &Value) -> Option<&str> {
    if let Some(reference) = property.get("$ref").and_then(Value::as_str) {
        return Some(ref_name(reference));
    }
    match property.get("allOf").and_then(Value::as_array) {
        Some(all_of) if all_of.len() == 1 => {
            all_of[0].get("$ref").and_then(Value::as_str).map(ref_name)
        }
        _ => None,
    }
}

/// The `properties` of a schema in spec order (empty if absent).
fn properties(schema: &Value) -> Vec<(&str, &Value)> {
    let Some(map) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    map.iter()
        .map(|(name, property)| (name.as_str(), property))
        .collect()
}

/// An inline `enum` with nothing that says which type it is. (An `enum`
/// list next to `type`, `$ref` or `allOf` is redundant and ignored.)
fn is_unresolved_enum(property: &Value) -> bool {
    property.get("enum").is_some()
        && property.get("allOf").is_none()
        && property.get("$ref").is_none()
        && property.get("type").is_none()
}

fn is_one_of(schema: &Value) -> bool {
    schema.get("oneOf").is_some()
}

fn is_nullable(schema: &Value) -> bool {
    schema.get("nullable").and_then(Value::as_bool) == Some(true)
}

/// Direct-reference graph between the object schemas that become structs.
fn direct_graph<'a>(objects: &Schemas<'a>) -> Graph<'a> {
    let mut graph = Graph::new();
    for (&name, schema) in objects {
        let edges = graph.entry(name).or_default();
        if is_one_of(schema) {
            continue;
        }
        for (_, property) in properties(schema) {
            if let Some(target) = direct_ref(property)
                && let Some((&key, target_schema)) = objects.get_key_value(target)
                && !is_one_of(target_schema)
            {
                edges.insert(key);
            }
        }
    }
    graph
}

/// Render the whole generated `objects.rs` file.
pub fn render(spec: &Value) -> Result<Rendered> {
    let (all, objects) = schemas(spec)?;
    check_inline_enums(&objects)?;
    let graph = direct_graph(&objects);
    let component = graph::components(&graph);
    let mut out = Rendered {
        text: String::new(),
        structs: 0,
        placeholders: Vec::new(),
        boxed: Vec::new(),
    };
    let mut uses = Uses::default();
    let mut items = Vec::new();
    for (&name, schema) in &objects {
        if is_one_of(schema) {
            items.push(render_placeholder(name, schema));
            out.placeholders.push(name.to_owned());
            continue;
        }
        let mut boxed = BTreeSet::new();
        for (field, property) in properties(schema) {
            let Some(target) = direct_ref(property) else {
                continue;
            };
            let is_edge = graph.get(name).is_some_and(|edges| edges.contains(target));
            if is_edge && component.get(target) == component.get(name) {
                boxed.insert(field);
                out.boxed.push(format!("{name}.{field}"));
            }
        }
        let renderer = StructRenderer {
            all: &all,
            objects: &objects,
            name,
        };
        items.push(renderer.render(schema, &boxed, &mut uses)?);
        out.structs += 1;
    }
    out.text = file_text(&items, &uses);
    Ok(out)
}

/// Fail on inline `enum` properties that name no type.
fn check_inline_enums(objects: &Schemas<'_>) -> Result<()> {
    let mut unresolved = Vec::new();
    for (name, schema) in objects {
        for (field, property) in properties(schema) {
            if is_unresolved_enum(property) {
                unresolved.push(format!("{name}.{field}"));
            }
        }
    }
    if !unresolved.is_empty() {
        bail!(
            "inline enum fields without a type: {}",
            unresolved.join(", ")
        );
    }
    Ok(())
}

/// Header, imports and items of the generated file.
fn file_text(items: &[String], uses: &Uses<'_>) -> String {
    let mut text = String::new();
    text.push_str("// @generated by `cargo xtask gen-model`. Do not edit.\n");
    text.push_str("//! Object structs from the OpenAPI spec. Do not edit.\n\n");
    if uses.map {
        text.push_str("use std::collections::BTreeMap;\n\n");
    }
    text.push_str("use serde::{Deserialize, Serialize};\n\n");
    if uses.date_time {
        text.push_str("use crate::JfDateTime;\n");
    }
    if uses.guid {
        text.push_str("use crate::JfGuid;\n");
    }
    if !uses.enums.is_empty() {
        let names: Vec<&str> = uses.enums.iter().copied().collect();
        text.push_str(&format!(
            "use crate::generated::enums::{{{}}};\n",
            names.join(", ")
        ));
    }
    text.push('\n');
    text.push_str(&items.join("\n"));
    text
}

/// A oneOf schema: a `serde_json::Value` alias until P1.5 models it.
fn render_placeholder(name: &str, schema: &Value) -> String {
    let mut out = String::new();
    push_doc(&mut out, schema);
    out.push_str("///\n/// oneOf schema: untyped placeholder until P1.5.\n");
    out.push_str(&format!("pub type {name} = serde_json::Value;\n"));
    out
}

/// First line of the schema description as a doc comment.
fn push_doc(out: &mut String, schema: &Value) {
    if let Some(description) = schema.get("description").and_then(Value::as_str) {
        let first = description.lines().next().unwrap_or("").trim();
        if !first.is_empty() {
            out.push_str(&format!("/// {first}\n"));
        }
    }
}

/// Renders the structs of one schema set.
struct StructRenderer<'set, 'spec> {
    /// Every schema in the spec (to tell enums from other kinds).
    all: &'set Schemas<'spec>,
    /// The object schemas, rendered as structs in the same file.
    objects: &'set Schemas<'spec>,
    /// The schema being rendered.
    name: &'set str,
}

impl<'spec> StructRenderer<'_, 'spec> {
    /// Render one struct, recording what it needs in `uses`.
    fn render(
        &self,
        schema: &Value,
        boxed: &BTreeSet<&str>,
        uses: &mut Uses<'spec>,
    ) -> Result<String> {
        let name = self.name;
        let mut out = String::new();
        push_doc(&mut out, schema);
        out.push_str("#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]\n");
        out.push_str("#[serde(default)]\n");
        out.push_str(&format!("pub struct {name} {{\n"));
        let mut seen = BTreeSet::new();
        for (json_name, property) in properties(schema) {
            let rust_name = naming::snake_case(json_name);
            if !seen.insert(rust_name.clone()) {
                bail!("schema {name}: JSON names map to the same Rust field `{rust_name}`");
            }
            let mut field_type = self.field_type(json_name, property, uses)?;
            if boxed.contains(json_name) {
                field_type = format!("Box<{field_type}>");
            }
            if is_nullable(property) {
                field_type = format!("Option<{field_type}>");
                out.push_str(&format!(
                    "    #[serde(rename = \"{json_name}\", skip_serializing_if = \"Option::is_none\")]\n"
                ));
            } else {
                out.push_str(&format!("    #[serde(rename = \"{json_name}\")]\n"));
            }
            out.push_str(&format!("    pub {rust_name}: {field_type},\n"));
        }
        out.push_str("}\n");
        Ok(out)
    }

    /// The Rust type for one property.
    fn field_type(&self, field: &str, property: &Value, uses: &mut Uses<'spec>) -> Result<String> {
        let context = format!("{}.{field}", self.name);
        if let Some(reference) = property.get("$ref").and_then(Value::as_str) {
            return self.ref_type(ref_name(reference), uses);
        }
        if let Some(all_of) = property.get("allOf").and_then(Value::as_array) {
            return match (all_of.len(), direct_ref(property)) {
                (1, Some(target)) => self.ref_type(target, uses),
                _ => bail!("{context}: allOf without a single $ref"),
            };
        }
        let format = property.get("format").and_then(Value::as_str);
        let rust_type = match property.get("type").and_then(Value::as_str) {
            Some("string") => match format {
                Some("date-time") => {
                    uses.date_time = true;
                    "JfDateTime".to_owned()
                }
                Some("uuid") => {
                    uses.guid = true;
                    "JfGuid".to_owned()
                }
                _ => "String".to_owned(),
            },
            Some("integer") => match format {
                Some("int32") => "i32".to_owned(),
                Some("int64") => "i64".to_owned(),
                other => bail!("{context}: unsupported integer format {other:?}"),
            },
            Some("number") => match format {
                Some("double") => "f64".to_owned(),
                Some("float") => "f32".to_owned(),
                other => bail!("{context}: unsupported number format {other:?}"),
            },
            Some("boolean") => "bool".to_owned(),
            Some("array") => {
                let items = property
                    .get("items")
                    .with_context(|| format!("{context}: array without items"))?;
                let item = self.field_type(&format!("{field}[]"), items, uses)?;
                format!("Vec<{item}>")
            }
            Some("object") => self.map_type(field, property, uses)?,
            other => bail!("{context}: unsupported property type {other:?}"),
        };
        Ok(rust_type)
    }

    /// An inline object: a `BTreeMap` for typed `additionalProperties`,
    /// otherwise free-form JSON.
    fn map_type(&self, field: &str, property: &Value, uses: &mut Uses<'spec>) -> Result<String> {
        let Some(values) = property
            .get("additionalProperties")
            .filter(|values| values.is_object())
        else {
            return Ok("serde_json::Value".to_owned());
        };
        let mut value_type = self.field_type(&format!("{field}*"), values, uses)?;
        if is_nullable(values) {
            value_type = format!("Option<{value_type}>");
        }
        uses.map = true;
        Ok(format!("BTreeMap<String, {value_type}>"))
    }

    /// The Rust type for a `$ref` target: objects by bare name (same file),
    /// string enums imported from `generated::enums`.
    fn ref_type(&self, target: &str, uses: &mut Uses<'spec>) -> Result<String> {
        if self.objects.contains_key(target) {
            return Ok(target.to_owned());
        }
        let Some((&key, schema)) = self.all.get_key_value(target) else {
            bail!("{}: $ref to unknown schema {target}", self.name);
        };
        if schema.get("enum").is_none() {
            bail!(
                "{}: $ref to {target}, which is neither object nor enum",
                self.name
            );
        }
        uses.enums.insert(key);
        Ok(target.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::render;

    #[test]
    fn renders_toy_struct() {
        let spec = json!({
            "components": {"schemas": {
                "Toy": {
                    "type": "object",
                    "description": "A toy.\nsecond line",
                    "properties": {
                        "Name": {"type": "string", "nullable": true},
                        "Id": {"type": "string", "format": "uuid"},
                        "When": {"type": "string", "format": "date-time"},
                        "Kind": {"$ref": "#/components/schemas/ToyKind"},
                        "Tags": {"type": "array", "items": {"type": "string"}},
                        "Meta": {"type": "object", "additionalProperties": {"type": "string", "nullable": true}}
                    }
                },
                "ToyKind": {"type": "string", "enum": ["A", "B"]}
            }}
        });
        let out = render(&spec).expect("toy spec renders");
        assert_eq!(out.structs, 1);
        assert!(out.placeholders.is_empty() && out.boxed.is_empty());
        let expected = [
            "// @generated by `cargo xtask gen-model`. Do not edit.",
            "//! Object structs from the OpenAPI spec. Do not edit.",
            "",
            "use std::collections::BTreeMap;",
            "",
            "use serde::{Deserialize, Serialize};",
            "",
            "use crate::JfDateTime;",
            "use crate::JfGuid;",
            "use crate::generated::enums::{ToyKind};",
            "",
            "/// A toy.",
            "#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]",
            "#[serde(default)]",
            "pub struct Toy {",
            "    #[serde(rename = \"Id\")]",
            "    pub id: JfGuid,",
            "    #[serde(rename = \"Kind\")]",
            "    pub kind: ToyKind,",
            "    #[serde(rename = \"Meta\")]",
            "    pub meta: BTreeMap<String, Option<String>>,",
            "    #[serde(rename = \"Name\", skip_serializing_if = \"Option::is_none\")]",
            "    pub name: Option<String>,",
            "    #[serde(rename = \"Tags\")]",
            "    pub tags: Vec<String>,",
            "    #[serde(rename = \"When\")]",
            "    pub when: JfDateTime,",
            "}",
        ]
        .join("\n")
            + "\n";
        assert_eq!(out.text, expected);
    }

    #[test]
    fn boxes_recursive_fields_and_renders_one_of_placeholders() {
        let spec = json!({
            "components": {"schemas": {
                "Node": {
                    "type": "object",
                    "properties": {
                        "Parent": {"allOf": [{"$ref": "#/components/schemas/Node"}], "nullable": true},
                        "Children": {"type": "array", "items": {"$ref": "#/components/schemas/Node"}},
                        "Other": {"$ref": "#/components/schemas/Leaf"},
                        "Reasons": {"type": "array", "enum": ["X"], "items": {"$ref": "#/components/schemas/Kind"}}
                    }
                },
                "Leaf": {"type": "object", "properties": {"Up": {"type": "array", "items": {"$ref": "#/components/schemas/Node"}}}},
                "Either": {"type": "object", "description": "One of two.", "oneOf": [
                    {"$ref": "#/components/schemas/Node"}, {"$ref": "#/components/schemas/Leaf"}
                ]},
                "Kind": {"type": "string", "enum": ["X"]}
            }}
        });
        let out = render(&spec).expect("recursive spec renders");
        assert_eq!(out.structs, 2);
        assert_eq!(out.placeholders, vec!["Either".to_owned()]);
        assert_eq!(out.boxed, vec!["Node.Parent".to_owned()]);
        let text = out.text;
        assert!(
            text.contains("    pub parent: Option<Box<Node>>,\n"),
            "{text}"
        );
        assert!(text.contains("    pub children: Vec<Node>,\n"), "{text}");
        assert!(text.contains("    pub other: Leaf,\n"), "{text}");
        assert!(text.contains("    pub reasons: Vec<Kind>,\n"), "{text}");
        assert!(
            text.contains("use crate::generated::enums::{Kind};\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "/// One of two.\n///\n/// oneOf schema: untyped placeholder until P1.5.\npub type Either = serde_json::Value;\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn untyped_inline_enum_is_an_error() {
        let spec = json!({"components": {"schemas": {
            "Bad": {"type": "object", "properties": {"E": {"enum": ["A"]}}}
        }}});
        let error = render(&spec).expect_err("untyped inline enum must fail");
        assert!(error.to_string().contains("Bad.E"), "{error}");
    }

    #[test]
    fn unknown_ref_is_an_error() {
        let spec = json!({"components": {"schemas": {
            "Bad": {"type": "object", "properties": {"X": {"$ref": "#/components/schemas/Nope"}}}
        }}});
        let error = render(&spec).expect_err("unknown $ref must fail");
        assert!(error.to_string().contains("Nope"), "{error}");
    }
}
