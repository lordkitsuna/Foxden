//! `HiddenImage`: library artwork an administrator deleted (ADR 0018).

use crate::ImageType;

/// An image left out of the item while its file stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenImage {
    pub kind: ImageType,
    pub path: String,
}

impl HiddenImage {
    /// Whether this hides an image of `kind` at `path`.
    #[must_use]
    pub fn hides(&self, kind: ImageType, path: &str) -> bool {
        self.kind == kind && self.path == path
    }
}
