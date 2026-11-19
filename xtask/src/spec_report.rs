//! `spec-report`: classify `components.schemas` by kind and count operations
//! per HTTP method in the Jellyfin OpenAPI spec.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::Context;
use serde_json::Value;

const DEFAULT_SPEC: &str = "spec/jellyfin-openapi-10.11.11.json";

const HTTP_METHODS: &[&str] = &["get", "post", "put", "delete", "patch", "head", "options"];

/// Schema kinds and operation counts of a spec.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// All schemas.
    pub schema_total: u64,
    /// Plain `type: object` schemas.
    pub object: u64,
    /// String enums.
    pub string_enum: u64,
    /// Integer or number enums.
    pub integer_enum: u64,
    /// `allOf` schemas.
    pub all_of: u64,
    /// `oneOf` schemas.
    pub one_of: u64,
    /// `anyOf` schemas.
    pub any_of: u64,
    /// Schemas that are none of the above, keyed by their `type` (or "-").
    pub other: BTreeMap<String, u64>,
    /// Operations per HTTP method.
    pub methods: BTreeMap<String, u64>,
}

/// Classify every schema and count every operation. Pure over the parsed
/// spec; nothing here touches the filesystem.
pub fn report(spec: &Value) -> Report {
    let mut report = Report::default();
    if let Some(schemas) = spec
        .get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
    {
        for schema in schemas.values() {
            report.schema_total += 1;
            classify(schema, &mut report);
        }
    }
    if let Some(paths) = spec.get("paths").and_then(Value::as_object) {
        for item in paths.values() {
            let Some(item) = item.as_object() else {
                continue;
            };
            for (key, operation) in item {
                if operation.is_object() && HTTP_METHODS.contains(&key.as_str()) {
                    *report.methods.entry(key.clone()).or_default() += 1;
                }
            }
        }
    }
    report
}

fn classify(schema: &Value, report: &mut Report) {
    let is_enum = schema
        .get("enum")
        .and_then(Value::as_array)
        .is_some_and(|values| !values.is_empty());
    let kind = schema.get("type").and_then(Value::as_str).unwrap_or("-");
    if is_enum && kind == "string" {
        report.string_enum += 1;
    } else if is_enum && (kind == "integer" || kind == "number") {
        report.integer_enum += 1;
    } else if schema.get("allOf").is_some() {
        report.all_of += 1;
    } else if schema.get("oneOf").is_some() {
        report.one_of += 1;
    } else if schema.get("anyOf").is_some() {
        report.any_of += 1;
    } else if kind == "object" {
        report.object += 1;
    } else {
        *report.other.entry(kind.to_owned()).or_default() += 1;
    }
}

/// `xtask spec-report [path]` entry point. Returns the process exit code.
pub fn run(spec_path: Option<&str>) -> anyhow::Result<i32> {
    let path = Path::new(spec_path.unwrap_or(DEFAULT_SPEC));
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let spec: Value =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let counts = report(&spec);
    let other_total: u64 = counts.other.values().sum();

    println!("schemas: {}", counts.schema_total);
    println!("  object: {}", counts.object);
    println!("  string enum: {}", counts.string_enum);
    println!("  integer enum: {}", counts.integer_enum);
    println!("  allOf: {}", counts.all_of);
    println!("  oneOf: {}", counts.one_of);
    println!("  anyOf: {}", counts.any_of);
    println!("  other: {other_total}");
    for (kind, count) in &counts.other {
        println!("    {kind}: {count}");
    }
    println!("operations:");
    if counts.methods.is_empty() {
        println!("  (none)");
    } else {
        for (method, count) in &counts.methods {
            println!("  {method}: {count}");
        }
        let total: u64 = counts.methods.values().sum();
        println!("  total: {total}");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(json: &str) -> Value {
        serde_json::from_str(json).expect("test JSON is valid")
    }

    #[test]
    fn classifies_kinds() {
        let spec_value = spec(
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
        let counts = report(&spec_value);
        assert_eq!(counts.schema_total, 8);
        assert_eq!(counts.object, 2);
        assert_eq!(counts.string_enum, 1);
        assert_eq!(counts.integer_enum, 1);
        assert_eq!(counts.all_of, 1);
        assert_eq!(counts.one_of, 1);
        assert_eq!(counts.any_of, 1);
        assert_eq!(counts.other, BTreeMap::from([("array".to_owned(), 1)]));
        assert_eq!(
            counts.methods,
            BTreeMap::from([("get".to_owned(), 2), ("post".to_owned(), 1)])
        );
    }

    #[test]
    fn empty_spec_has_no_counts() {
        let counts = report(&spec("{}"));
        assert_eq!(counts.schema_total, 0);
        assert!(counts.methods.is_empty());
    }
}
