//! Video naming rules (`Emby.Naming.Video`).

mod extra_rule;
mod extra_rule_type;
mod file_stack_rule;
mod format_3d_rule;
mod stub_type_rule;

pub use extra_rule::ExtraRule;
pub use extra_rule_type::ExtraRuleType;
pub use file_stack_rule::FileStackRule;
pub use file_stack_rule::PartNumbering;
pub use file_stack_rule::StackMatch;
pub use format_3d_rule::Format3DRule;
pub use stub_type_rule::StubTypeRule;
