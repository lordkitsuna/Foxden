//! `StubTypeRule`: a token that names the stub type of a disc stub file.

/// Maps a file-name token to a stub type, e.g. `dvd` → `dvd`
/// (`Emby.Naming.Video.StubTypeRule`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StubTypeRule {
    /// The token in the file name.
    pub token: &'static str,
    /// The stub type it means.
    pub stub_type: &'static str,
}

impl StubTypeRule {
    /// A rule; arguments in the C# constructor's order.
    #[must_use]
    pub const fn new(token: &'static str, stub_type: &'static str) -> Self {
        Self { token, stub_type }
    }
}
