//! Object schemas → Rust structs.
//!
//! Every `type: object` schema becomes a struct, except the oneOf schemas,
//! which are `serde_json::Value` placeholders until P1.5. A field whose
//! direct reference (`$ref` or single `allOf` ref, not array items or map
//! values) points back into its own strongly connected component is boxed.

use crate::gen_model::graph::{self, Graph};
use crate::gen_model::naming::snake_case;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The generated `objects.rs` plus what the generator decided.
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

/// Schemas that are object schemas (`type: object`).
fn object_schemas(spec: &Value) -> Result<BTreeMap<&str, &Value>> {
    let schemas = spec
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object)
        .context("missing components.schemas")?;
    Ok(schemas
        .iter()
        .filter(|(_, v)| v.get("type").and_then(Value::as_str) == Some("object"))
        .map(|(k, v)| (k.as_str(), v))
        .collect())
}

/// The schema name referenced by an OpenAPI `$ref` value.
fn ref_name(ref_value: &str) -> &str {
    ref_value
        .strip_prefix("#/components/schemas/")
        .unwrap_or(ref_value)
}

/// The schema a property references directly (`$ref` or single `allOf`).
fn direct_ref(prop: &Value) -> Option<&str> {
    if let Some(r) = prop.get("$ref").and_then(Value::as_str) {
        return Some(ref_name(r));
    }
    match prop.get("allOf").and_then(Value::as_array) {
        Some(all) if all.len() == 1 => all[0].get("$ref").and_then(Value::as_str).map(ref_name),
        _ => None,
    }
}

/// The `properties` map of a schema as a collected vector (empty if absent).
fn props_of(schema: &Value) -> Vec<(&String, &Value)> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|props| props.iter().collect())
        .unwrap_or_default()
}

/// An inline `enum` with nothing that says which type it is. (An `enum`
/// list next to `type`, `$ref` or `allOf` is redundant and ignored.)
fn is_unresolved_enum(prop: &Value) -> bool {
    prop.get("enum").is_some()
        && prop.get("allOf").is_none()
        && prop.get("$ref").is_none()
        && prop.get("type").is_none()
}

fn is_one_of(schema: &Value) -> bool {
    schema.get("oneOf").is_some()
}

/// Direct-reference graph between the object schemas that become structs.
fn direct_graph<'a>(schemas: &BTreeMap<&'a str, &'a Value>) -> Graph<'a> {
    let mut graph = Graph::new();
    for (&name, schema) in schemas {
        let edges = graph.entry(name).or_default();
        if is_one_of(schema) {
            continue;
        }
        for (_, prop) in props_of(schema) {
            if let Some(target) = direct_ref(prop)
                && let Some((&key, s)) = schemas.get_key_value(target)
                && !is_one_of(s)
            {
                edges.insert(key);
            }
        }
    }
    graph
}

/// Render the whole generated `objects.rs` file.
pub fn render(spec: &Value) -> Result<Rendered> {
    let schemas = object_schemas(spec)?;
    check_inline_enums(&schemas)?;
    let graph = direct_graph(&schemas);
    let component = graph::components(&graph);
    let mut out = Rendered {
        text: String::new(),
        structs: 0,
        placeholders: Vec::new(),
        boxed: Vec::new(),
    };
    let mut items = Vec::new();
    for (&name, schema) in &schemas {
        if is_one_of(schema) {
            items.push(render_placeholder(name, schema));
            out.placeholders.push(name.to_owned());
            continue;
        }
        let boxed: BTreeSet<&str> = props_of(schema)
            .into_iter()
            .filter(|(_, p)| {
                direct_ref(p).is_some_and(|t| {
                    graph.get(name).is_some_and(|e| e.contains(t))
                        && component.get(t) == component.get(name)
                })
            })
            .map(|(k, _)| k.as_str())
            .collect();
        out.boxed
            .extend(boxed.iter().map(|field| format!("{name}.{field}")));
        items.push(render_struct(&schemas, name, schema, &boxed)?);
        out.structs += 1;
    }
    let uses_btree_map = schemas.values().any(|s| !is_one_of(s) && has_map_field(s));
    out.text = file_text(&items, uses_btree_map);
    Ok(out)
}

/// Fail on inline `enum` properties that name no type.
fn check_inline_enums(schemas: &BTreeMap<&str, &Value>) -> Result<()> {
    let unresolved: Vec<String> = schemas
        .iter()
        .flat_map(|(name, s)| {
            props_of(s)
                .into_iter()
                .filter(|(_, p)| is_unresolved_enum(p))
                .map(move |(k, _)| format!("{name}.{k}"))
        })
        .collect();
    if !unresolved.is_empty() {
        bail!(
            "inline enum fields without a type: {}",
            unresolved.join(", ")
        );
    }
    Ok(())
}

/// Header, imports and items of the generated file.
fn file_text(items: &[String], uses_btree_map: bool) -> String {
    let mut text = String::new();
    text.push_str("// @generated by `cargo xtask gen-model`. Do not edit.\n");
    text.push_str("//! Object structs from the OpenAPI spec. Do not edit.\n\n");
    text.push_str("use serde::{Deserialize, Serialize};\n");
    for (ty, use_line) in [
        ("JfDateTime", "use crate::JfDateTime;\n"),
        ("JfGuid", "use crate::JfGuid;\n"),
    ] {
        if items.iter().any(|s| s.contains(ty)) {
            text.push_str(use_line);
        }
    }
    if uses_btree_map {
        text.push_str("use std::collections::BTreeMap;\n");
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
    if let Some(desc) = schema.get("description").and_then(Value::as_str) {
        let first = desc.lines().next().unwrap_or("").trim();
        if !first.is_empty() {
            out.push_str(&format!("/// {first}\n"));
        }
    }
}

/// Whether a schema has a property with an object `additionalProperties`.
fn has_map_field(schema: &Value) -> bool {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|props| {
            props.values().any(|p| {
                p.get("additionalProperties")
                    .and_then(Value::as_object)
                    .is_some()
            })
        })
}

/// Render one struct.
fn render_struct(
    schemas: &BTreeMap<&str, &Value>,
    name: &str,
    schema: &Value,
    boxed: &BTreeSet<&str>,
) -> Result<String> {
    let mut out = String::new();
    push_doc(&mut out, schema);
    out.push_str("#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]\n");
    out.push_str("#[serde(default)]\n");
    out.push_str(&format!("pub struct {name} {{\n"));
    let mut seen = BTreeSet::new();
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        for (json_name, prop) in props {
            let rust_name = snake_case(json_name);
            if !seen.insert(rust_name.clone()) {
                bail!("schema {name}: JSON names map to the same Rust field `{rust_name}`");
            }
            let ty = field_type(schemas, name, json_name, prop)?;
            let ty = if boxed.contains(json_name.as_str()) {
                format!("Box<{ty}>")
            } else {
                ty
            };
            let opt = prop.get("nullable").and_then(Value::as_bool) == Some(true);
            match opt {
                true => out.push_str(&format!(
                    "    #[serde(rename = \"{json_name}\", skip_serializing_if = \"Option::is_none\")]\n"
                )),
                false => out.push_str(&format!(
                    "    #[serde(rename = \"{json_name}\")]\n"
                )),
            }
            let ty = if opt { format!("Option<{ty}>") } else { ty };
            out.push_str(&format!("    pub {rust_name}: {ty},\n"));
        }
    }
    out.push_str("}\n");
    Ok(out)
}

/// The Rust type for one property.
fn field_type(
    schemas: &BTreeMap<&str, &Value>,
    schema_name: &str,
    prop_name: &str,
    prop: &Value,
) -> Result<String> {
    let ctx = format!("{schema_name}.{prop_name}");
    if let Some(r) = prop.get("$ref").and_then(Value::as_str) {
        return Ok(ref_type(schemas, ref_name(r)));
    }
    if let Some(all) = prop.get("allOf").and_then(Value::as_array) {
        let r = all
            .iter()
            .find_map(|e| e.get("$ref").and_then(Value::as_str));
        match (all.len(), r) {
            (1, Some(r)) => return Ok(ref_type(schemas, ref_name(r))),
            _ => bail!("{ctx}: allOf without a single $ref"),
        }
    }
    match prop.get("type").and_then(Value::as_str) {
        Some("string") => Ok(match prop.get("format").and_then(Value::as_str) {
            Some("date-time") => "JfDateTime".to_owned(),
            Some("uuid") => "JfGuid".to_owned(),
            _ => "String".to_owned(),
        }),
        Some("integer") => Ok(match prop.get("format").and_then(Value::as_str) {
            Some("int32") => "i32".to_owned(),
            Some("int64") => "i64".to_owned(),
            other => bail!("{ctx}: unsupported integer format {other:?}"),
        }),
        Some("number") => Ok(match prop.get("format").and_then(Value::as_str) {
            Some("double") => "f64".to_owned(),
            Some("float") => "f32".to_owned(),
            other => bail!("{ctx}: unsupported number format {other:?}"),
        }),
        Some("boolean") => Ok("bool".to_owned()),
        Some("array") => {
            let items = prop
                .get("items")
                .with_context(|| format!("{ctx}: array without items"))?;
            let item = field_type(schemas, schema_name, &format!("{prop_name}[]"), items)?;
            Ok(format!("Vec<{item}>"))
        }
        Some("object") => {
            let Some(ap) = prop.get("additionalProperties") else {
                return Ok("serde_json::Value".to_owned());
            };
            if ap.as_object().is_none() {
                return Ok("serde_json::Value".to_owned());
            }
            let value = field_type(schemas, schema_name, &format!("{prop_name}*"), ap)?;
            let value = if ap.get("nullable").and_then(Value::as_bool) == Some(true) {
                format!("Option<{value}>")
            } else {
                value
            };
            Ok(format!("BTreeMap<String, {value}>"))
        }
        other => bail!("{ctx}: unsupported property type {other:?}"),
    }
}

/// The Rust type for a `$ref` target (enum schemas → generated enums).
fn ref_type(schemas: &BTreeMap<&str, &Value>, target: &str) -> String {
    match schemas.get(target) {
        Some(_) => format!("crate::generated::objects::{target}"),
        None => format!("crate::generated::enums::{target}"),
    }
}

#[cfg(test)]
mod tests {
    use super::render;
    use serde_json::json;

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
        let out = render(&spec).unwrap();
        assert_eq!(out.structs, 1);
        assert!(out.placeholders.is_empty() && out.boxed.is_empty());
        let text = out.text;
        let expected = [
            "// @generated by `cargo xtask gen-model`. Do not edit.",
            "//! Object structs from the OpenAPI spec. Do not edit.",
            "",
            "use serde::{Deserialize, Serialize};",
            "use crate::JfDateTime;",
            "use crate::JfGuid;",
            "use std::collections::BTreeMap;",
            "",
            "/// A toy.",
            "#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]",
            "#[serde(default)]",
            "pub struct Toy {",
            "    #[serde(rename = \"Id\")]",
            "    pub id: JfGuid,",
            "    #[serde(rename = \"Kind\")]",
            "    pub kind: crate::generated::enums::ToyKind,",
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
        assert_eq!(text, expected);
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
        let out = render(&spec).unwrap();
        assert_eq!(out.structs, 2);
        assert_eq!(out.placeholders, vec!["Either".to_owned()]);
        assert_eq!(out.boxed, vec!["Node.Parent".to_owned()]);
        let text = out.text;
        assert!(text.contains("    pub parent: Option<Box<crate::generated::objects::Node>>,\n"));
        assert!(text.contains("    pub children: Vec<crate::generated::objects::Node>,\n"));
        assert!(text.contains("    pub other: crate::generated::objects::Leaf,\n"));
        assert!(text.contains("    pub reasons: Vec<crate::generated::enums::Kind>,\n"));
        assert!(text.contains(
            "/// One of two.\n///\n/// oneOf schema: untyped placeholder until P1.5.\npub type Either = serde_json::Value;\n"
        ));
    }

    #[test]
    fn untyped_inline_enum_is_an_error() {
        let spec = json!({"components": {"schemas": {
            "Bad": {"type": "object", "properties": {"E": {"enum": ["A"]}}}
        }}});
        let err = render(&spec)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(err.contains("Bad.E"), "{err}");
    }
}
