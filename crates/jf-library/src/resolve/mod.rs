//! Resolvers: which files and folders are which items.

mod movie_resolver;
mod resolved_movie;

pub use movie_resolver::resolve_movies;
pub use resolved_movie::ResolvedExtra;
pub use resolved_movie::ResolvedMovie;
