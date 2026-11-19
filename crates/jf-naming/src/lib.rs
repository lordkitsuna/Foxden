//! Pure filename parsing, port of Emby.Naming (L1).
//!
//! Modules follow the C# namespaces (`Emby.Naming.Common`,
//! `Emby.Naming.Video`, ...). Regex patterns are ported verbatim and compiled
//! case-insensitively, as the C# `RegexOptions.IgnoreCase` does.

pub mod common;
pub mod video;
