//! `spec-report`: classify `components.schemas` by kind and count operations
//! per HTTP method in the Jellyfin OpenAPI spec.

use anyhow::Context;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const DEFAULT_SPEC: &str = "spec/jellyfin-openapi-10.11.11.json";

const HTTP_METHODS: &[&str] = &["get", "post", "put", "delete", "patch", "head", "options"];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub schema_total: u64,
    pub object: u64,
    pub string_enum: u64,
    pub integer_enum: u64,
    pub all_of: u64,
    pub one_of: u64,
    pub any_of: u64,
    /// Schemas that are none of the above, keyed by their `type` (or "-").
    pub other: BTreeMap<String, u64>,
    /// Operations per HTTP method.
    pub methods: BTreeMap<String, u64>,
}

/// Classify every schema and count every operation. Pure over the parsed
/// spec; nothing here touches the filesystem.
pub fn report(spec: &Value) -> Report {
    let mut r = Report::default();
    if let Some(schemas) = spec
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(|s| s.as_object())
    {
        for value in schemas.values() {
            r.schema_total += 1;
            classify(value, &mut r);
        }
    }
    if let Some(paths) = spec.get("paths").and_then(|p| p.as_object()) {
        for item in paths.values() {
            let Some(item) = item.as_object() else {
                continue;
            };
            for (key, op) in item {
                if op.is_object() && HTTP_METHODS.contains(&key.as_str()) {
                    *r.methods.entry(key.clone()).or_default() += 1;
                }
            }
        }
    }
    r
}

fn classify(schema: &Value, r: &mut Report) {
    let is_enum = schema
        .get("enum")
        .and_then(Value::as_array)
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let ty = schema.get("type").and_then(Value::as_str).unwrap_or("-");
    if is_enum && ty == "string" {
        r.string_enum += 1;
    } else if is_enum && (ty == "integer" || ty == "number") {
        r.integer_enum += 1;
    } else if schema.get("allOf").is_some() {
        r.all_of += 1;
    } else if schema.get("oneOf").is_some() {
        r.one_of += 1;
    } else if schema.get("anyOf").is_some() {
        r.any_of += 1;
    } else if ty == "object" {
        r.object += 1;
    } else {
        *r.other.entry(ty.to_string()).or_default() += 1;
    }
}

/// `xtask spec-report [path]` entry point. Returns the process exit code.
pub fn run(spec_path: Option<&str>) -> Result<i32, anyhow::Error> {
    let path = Path::new(spec_path.unwrap_or(DEFAULT_SPEC));
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let spec: Value =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let r = report(&spec);
    let other_total: u64 = r.other.values().sum();

    println!("schemas: {}", r.schema_total);
    println!("  object: {}", r.object);
    println!("  string enum: {}", r.string_enum);
    println!("  integer enum: {}", r.integer_enum);
    println!("  allOf: {}", r.all_of);
    println!("  oneOf: {}", r.one_of);
    println!("  anyOf: {}", r.any_of);
    println!("  other: {other_total}");
    for (ty, count) in &r.other {
        println!("    {ty}: {count}");
    }
    println!("operations:");
    if r.methods.is_empty() {
        println!("  (none)");
    } else {
        for (method, count) in &r.methods {
            println!("  {method}: {count}");
        }
        let total: u64 = r.methods.values().sum();
        println!("  total: {total}");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(json: &str) -> Value {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn classifies_kinds() {
        let v = spec(
            r##"{
              "components": {"schemas": {
                "PlainObject": {"type": "object", "properties": {"A": {"type": "string"}}},
                "BareObject": {"type": "object"},
                "StrEnum": {"type": "string", "enum": ["x", "y"]},
                "IntEnum": {"type": "integer", "enum": [1, 2]},
                "All": {"type": "object", "allOf": [{"$ref": "#/components/schemas/BareObject"}]},
                "One": {"type": "object", "oneOf": [{"type": "object"}]},
                "Any": {"type": "object", "anyOf": [{"type": "object"}]},
                "FreeForm": {"type": "array", "items": {"type": "string"}}
              }},
              "paths": {
                "/a": {"get": {}, "post": {}},
                "/b": {"get": {"parameters": [{}]}}
              }
            }"##,
        );
        let r = report(&v);
        assert_eq!(r.schema_total, 8);
        assert_eq!(r.object, 2);
        assert_eq!(r.string_enum, 1);
        assert_eq!(r.integer_enum, 1);
        assert_eq!(r.all_of, 1);
        assert_eq!(r.one_of, 1);
        assert_eq!(r.any_of, 1);
        assert_eq!(r.other, BTreeMap::from([("array".to_string(), 1)]));
        assert_eq!(
            r.methods,
            BTreeMap::from([("get".to_string(), 2), ("post".to_string(), 1)])
        );
    }

    #[test]
    fn empty_spec_has_no_counts() {
        let r = report(&spec("{}"));
        assert_eq!(r.schema_total, 0);
        assert!(r.methods.is_empty());
    }
}
