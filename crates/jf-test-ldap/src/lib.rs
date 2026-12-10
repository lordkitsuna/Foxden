//! An in-process LDAP directory for sign-in tests (ADR 0063): plain LDAP
//! on a local port, simple binds, and searches with equality, presence,
//! `&`, `|` and `!` filters. Like real servers it accepts a bind with a
//! name and an empty password as an unauthenticated bind, so tests can
//! check that the client never relies on one.

mod directory;

pub use directory::Directory;
pub use directory::Entry;
pub use directory::Served;
