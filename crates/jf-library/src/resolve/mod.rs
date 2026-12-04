//! Resolvers: which files and folders are which items.

mod folder_files;
mod movie_resolver;
mod resolved_movie;
mod resolved_series;
mod series_resolver;

pub use movie_resolver::resolve_movies;
pub use resolved_movie::ResolvedExtra;
pub use resolved_movie::ResolvedMovie;
pub use resolved_series::ResolvedEpisode;
pub use resolved_series::ResolvedSeason;
pub use resolved_series::ResolvedSeries;
pub use series_resolver::resolve_series;
