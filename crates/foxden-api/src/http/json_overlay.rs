//! Reading a JSON body over a type's defaults, as `System.Text.Json` fills
//! a new object: properties the body names replace the constructor's
//! values (matched ignoring case), nested objects are filled the same way,
//! and everything else keeps its default.

use serde_json::Value;

/// Lays `body` over `base`.
pub fn overlay(base: &mut Value, body: Value) {
    match (base, body) {
        (Value::Object(base_fields), Value::Object(body_fields)) => {
            for (key, value) in body_fields {
                let existing = if base_fields.contains_key(&key) {
                    Some(key.clone())
                } else {
                    base_fields
                        .keys()
                        .find(|name| name.eq_ignore_ascii_case(&key))
                        .cloned()
                };
                match existing.and_then(|name| base_fields.get_mut(&name)) {
                    Some(slot) => overlay(slot, value),
                    None => {
                        base_fields.insert(key, value);
                    }
                }
            }
        }
        (base, body) => *base = body,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn named_properties_replace_and_objects_merge() {
        let mut base = json!({"Port": 8096, "Nested": {"A": 1, "B": 2}, "List": [1, 2]});
        overlay(
            &mut base,
            json!({"port": 9000, "nested": {"b": 3}, "List": [5], "Extra": true}),
        );
        assert_eq!(
            base,
            json!({"Port": 9000, "Nested": {"A": 1, "B": 3}, "List": [5], "Extra": true}),
            "matched ignoring case, nested defaults kept, arrays replaced"
        );
    }

    #[test]
    fn a_non_object_replaces() {
        let mut base = json!({"A": 1});
        overlay(&mut base, json!([1]));
        assert_eq!(base, json!([1]), "replaced");
    }
}
