//! `ExtraRuleType`: how an extra rule's token is compared.

/// Where an [`ExtraRule`](super::ExtraRule) token is looked for
/// (`Emby.Naming.Video.ExtraRuleType`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtraRuleType {
    /// The file name without extension ends with the token.
    #[default]
    Suffix,
    /// The file name without extension equals the token.
    Filename,
    /// The file name without extension matches the token as a regex.
    Regex,
    /// The parent directory name equals the token.
    DirectoryName,
}
