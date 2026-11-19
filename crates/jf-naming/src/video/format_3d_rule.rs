//! `Format3DRule`: a token that names a 3D format.

/// A 3D format token, optionally only after another token, e.g. `sbs`
/// after `hsbs` (`Emby.Naming.Video.Format3DRule`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format3DRule {
    /// The format token.
    pub token: &'static str,
    /// A token that must directly precede `token`, if any.
    pub preceding_token: Option<&'static str>,
}

impl Format3DRule {
    /// A rule; arguments in the C# constructor's order.
    #[must_use]
    pub const fn new(token: &'static str, preceding_token: Option<&'static str>) -> Self {
        Self {
            token,
            preceding_token,
        }
    }
}
