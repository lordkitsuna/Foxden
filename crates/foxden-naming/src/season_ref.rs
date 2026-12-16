//! `SeasonRef`: which season a season-level sidecar belongs to.

/// The season of `seasonNN-*`, `season-specials-*` or `season-all-*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeasonRef {
    /// A numbered season (`season01`); specials are `Number(0)`.
    Number(u32),
    /// Every season (`season-all`).
    All,
}
