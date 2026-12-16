//! Item query conditions on names: Jellyfin's search term and the sort
//! name ranges (`nameStartsWith`, `nameStartsWithOrGreater`,
//! `nameLessThan`).

use sqlx::Postgres;
use sqlx::QueryBuilder;

use crate::ItemQuery;

/// Characters that make Jellyfin treat a search term as a `LIKE` pattern.
const SEARCH_WILDCARDS: [char; 5] = ['%', '_', '[', ']', '^'];

/// Appends ` AND ...` conditions for the query's search term and name
/// ranges on `items i`.
///
/// The search is a substring of the clean name or of the lowercased
/// original title; a term with `% _ [ ] ^` is used as a raw `LIKE` pattern
/// instead (SQLite has no escape character there). Name ranges compare
/// the lowercased sort name with the lowercased value byte-wise, as
/// SQLite's `BINARY` collation does.
pub(crate) fn push_conditions(query: &ItemQuery, sql: &mut QueryBuilder<Postgres>) {
    if let Some(cleaned) = cleaned_search_term(query) {
        let original = query.search_term.as_deref().unwrap_or("").to_lowercase();
        if cleaned.contains(SEARCH_WILDCARDS) {
            sql.push(" AND (i.clean_name LIKE ")
                .push_bind(format!("%{}%", cleaned.trim_matches('%')))
                .push(" ESCAPE '' OR lower(i.original_title) LIKE ")
                .push_bind(original)
                .push(" ESCAPE '')");
        } else {
            sql.push(" AND (i.clean_name LIKE ")
                .push_bind(format!("%{}%", escape_like(&cleaned)))
                .push(" OR lower(i.original_title) LIKE ")
                .push_bind(format!("%{}%", escape_like(&original)))
                .push(")");
        }
    }
    if let Some(prefix) = non_blank(query.name_starts_with.as_deref()) {
        sql.push(" AND lower(i.sort_name) LIKE ")
            .push_bind(format!("{}%", escape_like(&prefix.to_lowercase())));
    }
    if let Some(start) = non_blank(query.name_starts_with_or_greater.as_deref()) {
        sql.push(" AND lower(i.sort_name) COLLATE \"C\" >= ")
            .push_bind(start.to_lowercase());
    }
    if let Some(end) = non_blank(query.name_less_than.as_deref()) {
        sql.push(" AND lower(i.sort_name) COLLATE \"C\" < ")
            .push_bind(end.to_lowercase());
    }
}

/// The search term as Jellyfin compares it (`GetCleanValue`).
pub(crate) fn cleaned_search_term(query: &ItemQuery) -> Option<String> {
    let term = query
        .search_term
        .as_deref()
        .filter(|term| !term.is_empty())?;
    Some(foxden_core::clean_name(term))
}

/// Escapes `%`, `_` and `\` for a `LIKE` pattern (default escape `\`).
pub(crate) fn escape_like(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// `value` unless it is missing or whitespace (`IsNullOrWhiteSpace`).
fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}
