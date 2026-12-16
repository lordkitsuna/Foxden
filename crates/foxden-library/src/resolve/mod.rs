//! Resolvers: which files and folders are which items.

mod folder_files;
mod home_video_resolver;
mod movie_resolver;
mod music_resolver;
mod playlist_files;
mod resolved_home_videos;
mod resolved_movie;
mod resolved_music;
mod resolved_series;
mod series_resolver;

pub use home_video_resolver::resolve_home_videos;
pub use movie_resolver::resolve_movies;
pub use movie_resolver::resolve_music_videos;
pub use music_resolver::resolve_music;
pub use playlist_files::PLAYLIST_EXTENSIONS;
pub use playlist_files::is_playlist_file;
pub use playlist_files::playlist_files;
pub use resolved_home_videos::HomeVideo;
pub use resolved_home_videos::HomeVideoFolder;
pub use resolved_home_videos::ResolvedHomeVideos;
pub use resolved_movie::ResolvedExtra;
pub use resolved_movie::ResolvedMovie;
pub use resolved_music::ResolvedAlbum;
pub use resolved_music::ResolvedArtist;
pub use resolved_music::ResolvedMusic;
pub use resolved_music::ResolvedTrack;
pub use resolved_series::ResolvedEpisode;
pub use resolved_series::ResolvedSeason;
pub use resolved_series::ResolvedSeries;
pub use series_resolver::resolve_mixed_series;
pub use series_resolver::resolve_series;
