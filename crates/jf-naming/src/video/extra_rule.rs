//! `ExtraRule`: a token that marks a file as an extra.

use jf_core::ExtraType;

use crate::common::MediaType;
use crate::video::ExtraRuleType;

/// A rule that marks a file as an extra (`Emby.Naming.Video.ExtraRule`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtraRule {
    /// The kind of extra a match means.
    pub extra_type: ExtraType,
    /// How `token` is compared.
    pub rule_type: ExtraRuleType,
    /// The text (or regex, for [`ExtraRuleType::Regex`]) to look for.
    pub token: &'static str,
    /// The media kind the rule applies to.
    pub media_type: MediaType,
}

impl ExtraRule {
    /// A rule; arguments in the C# constructor's order.
    #[must_use]
    pub const fn new(
        extra_type: ExtraType,
        rule_type: ExtraRuleType,
        token: &'static str,
        media_type: MediaType,
    ) -> Self {
        Self {
            extra_type,
            rule_type,
            token,
            media_type,
        }
    }
}
