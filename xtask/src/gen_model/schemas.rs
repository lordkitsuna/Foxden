//! Lookups on the spec's `components.schemas`.

use std::collections::BTreeMap;

use anyhow::Context;
use anyhow::Result;
use serde_json::Map;
use serde_json::Value;

/// Schemas by name.
pub type Schemas<'spec> = BTreeMap<&'spec str, &'spec Value>;

/// Every schema in `components.schemas`.
pub fn all(spec: &Value) -> Result<Schemas<'_>> {
    let map = spec
        .get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .context("missing components.schemas")?;
    let mut schemas = Schemas::new();
    for (name, schema) in map {
        schemas.insert(name.as_str(), schema);
    }
    Ok(schemas)
}

/// The object schemas (`type: object`) among `all`.
pub fn objects<'spec>(all: &Schemas<'spec>) -> Schemas<'spec> {
    let mut objects = Schemas::new();
    for (&name, &schema) in all {
        if schema.get("type").and_then(Value::as_str) == Some("object") {
            objects.insert(name, schema);
        }
    }
    objects
}

/// The schema name referenced by an OpenAPI `$ref` value.
pub fn ref_name(reference: &str) -> &str {
    reference
        .strip_prefix("#/components/schemas/")
        .unwrap_or(reference)
}

/// The schema a property references directly (`$ref` or single `allOf`).
pub fn direct_ref(property: &Value) -> Option<&str> {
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

/// The `properties` of a schema in name order, not the spec's (empty if
/// absent).
pub fn properties(schema: &Value) -> Vec<(&str, &Value)> {
    let Some(map) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    sorted_entries(map)
}

/// The entries of a JSON object sorted by key in byte order, the order of
/// `String`'s `Ord`. serde_json's maps keep that order only while no crate
/// in the build enables its `preserve_order` feature (then they keep the
/// spec's); sorting here keeps the generated code the same either way.
pub fn sorted_entries(map: &Map<String, Value>) -> Vec<(&str, &Value)> {
    let mut entries = Vec::with_capacity(map.len());
    for (key, value) in map {
        entries.push((key.as_str(), value));
    }
    entries.sort_unstable_by_key(|entry| entry.0);
    entries
}

/// The values of a string enum schema (`None` if `schema` is not one).
pub fn enum_values(schema: &Value) -> Option<Vec<&str>> {
    let list = schema.get("enum").and_then(Value::as_array)?;
    let mut values = Vec::with_capacity(list.len());
    for item in list {
        values.push(item.as_str()?);
    }
    Some(values)
}

pub fn is_one_of(schema: &Value) -> bool {
    schema.get("oneOf").is_some()
}

pub fn is_nullable(schema: &Value) -> bool {
    schema.get("nullable").and_then(Value::as_bool) == Some(true)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::properties;

    #[test]
    fn properties_are_in_byte_order_whatever_the_map_keeps() {
        let schema = json!({"type": "object", "properties": {
            "b": {}, "Id": {}, "a": {}, "IsFolder": {}, "B": {}
        }});
        let mut names = Vec::new();
        for (name, _) in properties(&schema) {
            names.push(name);
        }
        assert_eq!(
            names,
            ["B", "Id", "IsFolder", "a", "b"],
            "properties sort by key bytes"
        );
    }
}
