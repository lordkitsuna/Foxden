//! The `use` block of the generated `objects.rs`.

use std::collections::BTreeSet;

/// A fixed import the generated code may need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Import {
    BTreeMap,
    JfDateTime,
    JfGuid,
    Lenient,
    Tagged,
    Value,
}

/// What the generated items use, collected while rendering.
#[derive(Debug, Default)]
pub struct Imports<'spec> {
    /// Fixed imports.
    fixed: BTreeSet<Import>,
    /// Enum schemas referenced by name.
    enums: BTreeSet<&'spec str>,
}

impl<'spec> Imports<'spec> {
    pub fn add(&mut self, import: Import) {
        self.fixed.insert(import);
    }

    pub fn add_enum(&mut self, name: &'spec str) {
        self.enums.insert(name);
    }

    /// The `use` lines, grouped std / external / crate.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        if self.fixed.contains(&Import::BTreeMap) {
            text.push_str("use std::collections::BTreeMap;\n\n");
        }
        text.push_str("use serde::{Deserialize, Serialize};\n");
        if self.fixed.contains(&Import::Value) {
            text.push_str("use serde_json::Value;\n");
        }
        text.push('\n');
        let crate_lines = [
            (Import::JfDateTime, "use crate::JfDateTime;\n"),
            (Import::JfGuid, "use crate::JfGuid;\n"),
        ];
        for (import, line) in crate_lines {
            if self.fixed.contains(&import) {
                text.push_str(line);
            }
        }
        if !self.enums.is_empty() {
            let names: Vec<&str> = self.enums.iter().copied().collect();
            text.push_str(&format!(
                "use crate::generated::enums::{{{}}};\n",
                names.join(", ")
            ));
        }
        if self.fixed.contains(&Import::Lenient) {
            text.push_str("use crate::manual::lenient::Lenient;\n");
        }
        if self.fixed.contains(&Import::Tagged) {
            text.push_str("use crate::manual::tagged::Tagged;\n");
        }
        text
    }
}
