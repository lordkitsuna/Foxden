//! `CopyRows`: rows for one table in PostgreSQL's `COPY` text format,
//! for chosen columns (the Jellyfin importer's bulk path, ADR 0059).

use chrono::DateTime;
use chrono::SecondsFormat;
use chrono::Utc;
use uuid::Uuid;

/// One column value of a row.
#[derive(Debug, Clone, PartialEq)]
pub enum CopyValue<'a> {
    /// SQL `NULL`, for any nullable column.
    Null,
    /// A `text` (or `jsonb`) column.
    Text(&'a str),
    /// A `boolean` column.
    Bool(bool),
    /// An `integer` or `bigint` column.
    Integer(i64),
    /// A `real` or `double precision` column.
    Float(f64),
    /// A `uuid` column.
    Uuid(Uuid),
    /// A `timestamptz` column.
    Timestamp(DateTime<Utc>),
    /// A `text[]` column.
    TextArray(&'a [String]),
    /// A `text[]` column with null elements.
    NullableTextArray(&'a [Option<String>]),
    /// A `bigint[]` or `integer[]` column.
    IntegerArray(&'a [i64]),
    /// A `bytea` column.
    Bytes(&'a [u8]),
}

impl<'a> CopyValue<'a> {
    /// `Null` for `None`.
    #[must_use]
    pub fn text(value: Option<&'a str>) -> Self {
        value.map_or(Self::Null, Self::Text)
    }

    /// `Null` for `None`.
    #[must_use]
    pub fn integer(value: Option<i64>) -> Self {
        value.map_or(Self::Null, Self::Integer)
    }

    /// `Null` for `None`.
    #[must_use]
    pub fn float(value: Option<f64>) -> Self {
        value.map_or(Self::Null, Self::Float)
    }

    /// `Null` for `None`.
    #[must_use]
    pub fn timestamp(value: Option<DateTime<Utc>>) -> Self {
        value.map_or(Self::Null, Self::Timestamp)
    }

    /// `Null` for `None`.
    #[must_use]
    pub fn uuid(value: Option<Uuid>) -> Self {
        value.map_or(Self::Null, Self::Uuid)
    }
}

/// Rows for `COPY <table> (<columns>) FROM STDIN`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRows {
    table: &'static str,
    columns: &'static [&'static str],
    text: String,
    rows: usize,
}

impl CopyRows {
    /// No rows yet for `columns` of `table`.
    #[must_use]
    pub const fn new(table: &'static str, columns: &'static [&'static str]) -> Self {
        Self {
            table,
            columns,
            text: String::new(),
            rows: 0,
        }
    }

    /// Adds a row, one value per column in order.
    ///
    /// # Panics
    /// The row has a different number of values (a bug in the caller).
    pub fn push(&mut self, values: &[CopyValue<'_>]) {
        assert_eq!(
            values.len(),
            self.columns.len(),
            "a row of {} has one value per column {:?}",
            self.table,
            self.columns
        );
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                self.text.push('\t');
            }
            write_value(&mut self.text, value);
        }
        self.text.push('\n');
        self.rows += 1;
    }

    /// The table.
    #[must_use]
    pub const fn table(&self) -> &'static str {
        self.table
    }

    /// The columns filled.
    #[must_use]
    pub const fn columns(&self) -> &'static [&'static str] {
        self.columns
    }

    /// The rows as `COPY` text.
    #[must_use]
    pub fn as_text(&self) -> &str {
        &self.text
    }

    /// How many rows there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.rows
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.rows == 0
    }
}

/// Lowercase hexadecimal digits by value.
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

fn write_value(out: &mut String, value: &CopyValue<'_>) {
    match value {
        CopyValue::Null => out.push_str("\\N"),
        CopyValue::Text(text) => escape_into(out, text),
        CopyValue::Bool(flag) => out.push(if *flag { 't' } else { 'f' }),
        CopyValue::Integer(number) => out.push_str(&number.to_string()),
        CopyValue::Float(number) => out.push_str(&number.to_string()),
        CopyValue::Uuid(id) => out.push_str(&id.hyphenated().to_string()),
        CopyValue::Timestamp(time) => {
            out.push_str(&time.to_rfc3339_opts(SecondsFormat::AutoSi, true));
        }
        CopyValue::TextArray(items) => {
            let items: Vec<Option<&str>> = items.iter().map(|item| Some(item.as_str())).collect();
            escape_into(out, &text_array_literal(&items));
        }
        CopyValue::NullableTextArray(items) => {
            let items: Vec<Option<&str>> = items.iter().map(Option::as_deref).collect();
            escape_into(out, &text_array_literal(&items));
        }
        CopyValue::IntegerArray(items) => {
            out.push('{');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&item.to_string());
            }
            out.push('}');
        }
        CopyValue::Bytes(bytes) => {
            // `\x<hex>`, its backslash escaped for COPY.
            out.push_str("\\\\x");
            for byte in *bytes {
                out.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
                out.push(char::from(HEX_DIGITS[usize::from(byte & 0x0f)]));
            }
        }
    }
}

/// An array literal `{"a",NULL}`, each element quoted.
fn text_array_literal(items: &[Option<&str>]) -> String {
    let mut literal = String::from("{");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            literal.push(',');
        }
        let Some(item) = item else {
            literal.push_str("NULL");
            continue;
        };
        literal.push('"');
        for character in item.chars() {
            if matches!(character, '"' | '\\') {
                literal.push('\\');
            }
            literal.push(character);
        }
        literal.push('"');
    }
    literal.push('}');
    literal
}

/// `text` with COPY's special characters escaped.
fn escape_into(out: &mut String, text: &str) {
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_in_copy_text() {
        let mut rows = CopyRows::new("t", &["a", "b", "c", "d", "e"]);
        let tags = vec!["one".to_owned(), "say \"hi\"\\".to_owned()];
        rows.push(&[
            CopyValue::Text("tab\there\nnew\\"),
            CopyValue::Null,
            CopyValue::Bool(true),
            CopyValue::TextArray(&tags),
            CopyValue::Bytes(&[0xab, 0x01]),
        ]);
        assert_eq!(
            rows.as_text(),
            "tab\\there\\nnew\\\\\t\\N\tt\t{\"one\",\"say \\\\\"hi\\\\\"\\\\\\\\\"}\t\\\\xab01\n"
        );
        assert_eq!(rows.len(), 1);
        let mut nullable = CopyRows::new("t", &["a"]);
        nullable.push(&[CopyValue::NullableTextArray(&[Some("x".to_owned()), None])]);
        assert_eq!(nullable.as_text(), "{\"x\",NULL}\n");
    }
}
