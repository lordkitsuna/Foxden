//! `gen-model`: generate wire types for `foxden-model` from the OpenAPI spec.
//!
//! `cargo xtask gen-model` writes the generated files;
//! `cargo xtask gen-model --check` regenerates in memory and exits 1 if any
//! file on disk differs (no writes).

mod command;
mod enums;
mod graph;
mod imports;
mod naming;
mod objects;
mod one_of;
mod schemas;
mod struct_renderer;

pub use command::Mode;
pub use command::run;
