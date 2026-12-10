//! An example plugin for jellyfin-rs (ADR 0061, `docs/plugins.md`): a
//! separate program that registers itself, follows the event feed and
//! posts chosen events to a chat webhook. It uses only the public API.

mod notifier;

pub use notifier::Notifier;
pub use notifier::Options;
pub use notifier::PLUGIN_ID;
pub use notifier::PLUGIN_VERSION;
