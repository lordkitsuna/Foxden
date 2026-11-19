//! `gen-model`: generate wire types for `jf-model` from the OpenAPI spec.
//!
//! `cargo xtask gen-model` writes the generated files;
//! `cargo xtask gen-model --check` regenerates in memory and exits 1 if any
//! file on disk differs (no writes).

mod command;
mod enums;
mod graph;
mod naming;
mod objects;

pub use command::Mode;
pub use command::run;
