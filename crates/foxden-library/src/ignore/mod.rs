//! Which files and folders a library scan skips: Jellyfin's resolver
//! ignore rules.

mod core_ignore_rule;
mod dot_ignore_rules;
mod ignore_patterns;
mod wildcard;

pub use core_ignore_rule::ParentKind;
pub use core_ignore_rule::is_core_ignored;
pub use dot_ignore_rules::DotIgnoreRules;
pub use ignore_patterns::is_ignored_path;
