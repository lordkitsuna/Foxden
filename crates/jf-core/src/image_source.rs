//! `ImageSource`: where an item image came from.

use crate::name_enum::name_enum;

name_enum! {
    /// Where an item image came from; scans rebuild folder artwork each
    /// time and keep the others until their source is read again.
    pub enum ImageSource {
        /// Artwork files found beside the media.
        Folder,
        /// A picture embedded in the media file, extracted to the cache.
        Embedded,
        /// An NFO `<thumb>`: a local path or a URL fetched on first use.
        Nfo,
        /// Uploaded through the API, stored under the data folder; wins
        /// over the other sources of its kind (ADR 0018).
        Uploaded,
        /// A remote library's picture (rustpiped, ADR 0010): its address
        /// until the sync downloads it into the metadata folder; the sync
        /// replaces it, and leaves the other sources alone.
        Remote,
        /// A folder's or album's primary image when it has none of its
        /// own: a child's image file, as Jellyfin's folder image
        /// providers take it (they copy the file; here it is the same
        /// file). Rebuilt by each scan.
        Child,
        /// A playlist's or genre's collage of its items' pictures, drawn
        /// into its metadata folder (Jellyfin's dynamic image providers);
        /// remade after scans and edits when the pictures change.
        Collage,
    }
}
