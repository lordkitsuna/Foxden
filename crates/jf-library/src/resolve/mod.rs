//! Resolvers: which files and folders are which items.

mod folder_files;
mod movie_resolver;
mod music_resolver;
mod resolved_movie;
mod resolved_music;
mod resolved_series;
mod series_resolver;

pub use movie_resolver::resolve_movies;
pub use movie_resolver::resolve_music_videos;
pub use music_resolver::resolve_music;
pub use resolved_movie::ResolvedExtra;
pub use resolved_movie::ResolvedMovie;
pub use resolved_music::ResolvedAlbum;
pub use resolved_music::ResolvedArtist;
pub use resolved_music::ResolvedMusic;
pub use resolved_music::ResolvedTrack;
pub use resolved_series::ResolvedEpisode;
pub use resolved_series::ResolvedSeason;
pub use resolved_series::ResolvedSeries;
pub use series_resolver::resolve_series;
