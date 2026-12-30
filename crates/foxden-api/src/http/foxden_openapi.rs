//! The OpenAPI description of our own `/foxden/` routes (P20.8),
//! `docs/foxden-openapi.json`: each route's `FoxdenDoc` row (next to its
//! `ApiRoute` row) gives its summary, access, query, body and answers;
//! the schemas come from the request and answer types themselves
//! (`schemars`), so they follow the code. A test keeps the document
//! current and every `/foxden/` route described.

use std::collections::BTreeMap;

use axum::http::Method;
use schemars::JsonSchema;
use schemars::Schema;
use schemars::SchemaGenerator;
use schemars::generate::Contract;
use schemars::generate::SchemaSettings;
use serde_json::Value;
use serde_json::json;

/// Builds the schema of a type, registering what it refers to.
pub type SchemaFn = fn(&mut SchemaGenerator) -> Schema;

/// The schema of `T` (a reference to its component).
#[must_use]
pub fn schema<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<T>()
}

/// One `/foxden/` route's description.
#[derive(Debug, Clone)]
pub struct FoxdenDoc {
    pub method: Method,
    pub path: &'static str,
    pub summary: &'static str,
    pub access: Access,
    pub query: &'static [QueryDoc],
    pub body: Option<BodyDoc>,
    /// The answers besides those of `access` (401, 403) and a malformed
    /// request (400).
    pub answers: &'static [AnswerDoc],
}

/// Who may call a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Anonymous,
    /// Any signed-in user (some routes check more themselves).
    User,
    /// An administrator.
    Administrator,
}

/// A query parameter.
#[derive(Debug, Clone, Copy)]
pub struct QueryDoc {
    pub name: &'static str,
    pub description: &'static str,
    pub kind: QueryKind,
    pub required: bool,
}

/// A query parameter's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryKind {
    Text,
    Guid,
    Integer,
    DateTime,
}

/// A request body.
#[derive(Debug, Clone, Copy)]
pub enum BodyDoc {
    Json(SchemaFn),
    /// A PNG, JPEG, WebP or GIF picture.
    Image,
}

/// One answer.
#[derive(Debug, Clone, Copy)]
pub struct AnswerDoc {
    pub status: u16,
    pub description: &'static str,
    pub content: Option<SchemaFn>,
}

impl AnswerDoc {
    /// An answer without a body.
    #[must_use]
    pub const fn status(status: u16, description: &'static str) -> Self {
        Self {
            status,
            description,
            content: None,
        }
    }

    /// A JSON answer.
    #[must_use]
    pub const fn json(status: u16, description: &'static str, content: SchemaFn) -> Self {
        Self {
            status,
            description,
            content: Some(content),
        }
    }
}

impl QueryDoc {
    /// An optional parameter.
    #[must_use]
    pub const fn optional(name: &'static str, kind: QueryKind, description: &'static str) -> Self {
        Self {
            name,
            description,
            kind,
            required: false,
        }
    }

    /// A required parameter.
    #[must_use]
    pub const fn required(name: &'static str, kind: QueryKind, description: &'static str) -> Self {
        Self {
            name,
            description,
            kind,
            required: true,
        }
    }
}

/// The document for `docs`, pretty-printed with a final newline.
///
/// # Panics
/// Never: a `serde_json::Value` always serializes.
#[must_use]
pub fn document(docs: &[&FoxdenDoc]) -> String {
    let mut requests = settings(Contract::Deserialize).into_generator();
    let mut answers = settings(Contract::Serialize).into_generator();
    let mut paths: BTreeMap<String, serde_json::Map<String, Value>> = BTreeMap::new();
    for doc in docs {
        let operation = operation(doc, &mut requests, &mut answers);
        paths
            .entry(doc.path.to_owned())
            .or_default()
            .insert(doc.method.as_str().to_ascii_lowercase(), operation);
    }
    // A type both sent and answered keeps its request form.
    let mut schemas = answers.take_definitions(true);
    schemas.extend(requests.take_definitions(true));
    let schemas: BTreeMap<String, Value> = schemas.into_iter().collect();
    let document = json!({
        "openapi": "3.0.4",
        "info": {
            "title": "Foxden extensions",
            "description": "The routes Foxden adds under /foxden/, next to the Jellyfin 10.11.11 API. Generated from the route tables (cargo xtask foxden-openapi).",
            "version": "1"
        },
        "paths": paths,
        "components": {
            "securitySchemes": {
                "MediaBrowser": {
                    "type": "apiKey",
                    "in": "header",
                    "name": "Authorization",
                    "description": "As for the Jellyfin API: `MediaBrowser Token=\"...\"` (or `X-Emby-Token`, or `api_key` in the query)."
                }
            },
            "schemas": schemas
        }
    });
    let mut text = serde_json::to_string_pretty(&document).expect("a JSON value serializes");
    text.push('\n');
    text
}

fn settings(contract: Contract) -> SchemaSettings {
    let mut settings = SchemaSettings::openapi3();
    settings.contract = contract;
    settings
}

fn operation(
    doc: &FoxdenDoc,
    requests: &mut SchemaGenerator,
    answers: &mut SchemaGenerator,
) -> Value {
    let mut parameters = Vec::new();
    for name in path_parameters(doc.path) {
        parameters.push(json!({
            "name": name,
            "in": "path",
            "required": true,
            "schema": path_schema(name)
        }));
    }
    for query in doc.query {
        parameters.push(json!({
            "name": query.name,
            "in": "query",
            "required": query.required,
            "description": query.description,
            "schema": query_schema(query.kind)
        }));
    }
    let mut responses = serde_json::Map::new();
    for answer in doc.answers {
        let mut response = json!({"description": answer.description});
        if let Some(content) = answer.content {
            response["content"] = json!({"application/json": {"schema": content(answers)}});
        }
        responses.insert(answer.status.to_string(), response);
    }
    responses.entry("400").or_insert_with(
        || json!({"description": "A malformed request: an id, a parameter or the body."}),
    );
    if doc.access != Access::Anonymous {
        responses.insert("401".to_owned(), json!({"description": "Not signed in."}));
    }
    if doc.access == Access::Administrator {
        responses.insert(
            "403".to_owned(),
            json!({"description": "Not an administrator."}),
        );
    }
    let mut operation = json!({
        "summary": doc.summary,
        "responses": responses,
    });
    if !parameters.is_empty() {
        operation["parameters"] = Value::Array(parameters);
    }
    match doc.body {
        Some(BodyDoc::Json(body)) => {
            operation["requestBody"] = json!({
                "required": true,
                "content": {"application/json": {"schema": body(requests)}}
            });
        }
        Some(BodyDoc::Image) => {
            let picture = json!({"schema": {"type": "string", "format": "binary"}});
            operation["requestBody"] = json!({
                "required": true,
                "content": {
                    "image/png": picture,
                    "image/jpeg": picture,
                    "image/webp": picture,
                    "image/gif": picture
                }
            });
        }
        None => {}
    }
    if doc.access != Access::Anonymous {
        operation["security"] = json!([{"MediaBrowser": []}]);
    }
    operation
}

fn path_parameters(path: &str) -> Vec<&str> {
    path.split('/')
        .filter_map(|segment| segment.strip_prefix('{')?.strip_suffix('}'))
        .collect()
}

/// A path parameter's type: an id in GUID form, but for the few that
/// are not (a Denkeeper command's number, a guest link's code, which is
/// 32 hex digits without dashes).
fn path_schema(name: &str) -> Value {
    match name {
        "commandId" => json!({"type": "integer", "format": "int64"}),
        "code" => json!({"type": "string"}),
        _ => json!({"type": "string", "format": "uuid"}),
    }
}

fn query_schema(kind: QueryKind) -> Value {
    match kind {
        QueryKind::Text => json!({"type": "string"}),
        QueryKind::Guid => json!({"type": "string", "format": "uuid"}),
        QueryKind::Integer => json!({"type": "integer", "format": "int32"}),
        QueryKind::DateTime => json!({"type": "string", "format": "date-time"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_parameters_that_are_not_guids_say_so() {
        assert_eq!(
            path_schema("commandId"),
            json!({"type": "integer", "format": "int64"}),
            "Denkeeper's command number"
        );
        assert_eq!(
            path_schema("code"),
            json!({"type": "string"}),
            "a guest link's code has no dashes"
        );
        assert_eq!(
            path_schema("userId"),
            json!({"type": "string", "format": "uuid"})
        );
    }
}
