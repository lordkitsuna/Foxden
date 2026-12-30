# Importing a Jellyfin installation

`foxden import` moves a Jellyfin 10.11 installation, or one on
Jellyfin's unstable builds (see below), into a new Foxden installation,
once (ADR 0059): users can sign in with their
passwords, devices stay signed in, and watched state, favourites,
playlists and collections carry over. Jellyfin's files are only read.

## What is imported

- Configuration: `system`, `network`, `branding`, `encoding`, `metadata`,
  `xbmcmetadata`, `subtitles` and `livetv` XML become this server's TOML
  files. Host-specific settings (metadata and cache folders, the ffmpeg
  binary, the transcode folder) are set back to this server's defaults
  and listed at the end.
- The server's id (`data/device.txt`), so clients know the server again.
- Libraries with their options and media folders, keeping their ids.
- Users: password hashes as Jellyfin wrote them, permissions, policies,
  preferences, access schedules, profile images; API keys and devices
  (sessions stay valid); display preferences; the activity log.
- Items with their ids: metadata, your edits and locked fields, people,
  provider ids, media streams, chapters, attachments, keyframes, media
  segments, and the file facts that let the first scan skip probing
  unchanged files.
- Images: pictures in Jellyfin's metadata folder are copied (hard-linked
  when on the same file system) and kept like uploaded images; artwork
  beside the media is used where it is.
- User data (played, positions, favourites, ratings, stream choices),
  playlists with their owner and shares, and collections.

Databases Jellyfin never ran its May 2026 user name migrations on
(`AddNormalizedUsername`; seen in a Jellyfin 12.4 installation) are read
too: the importer fills the names in as Jellyfin's migration would.

## What is not

- `database.xml`, `logging.default.json` and Jellyfin's migration state.
- Plugins and their settings, and items of plugin-defined types (listed).
- Chapter images and trickplay tiles (this server does not make or
  serve them yet; the trickplay descriptions are kept).
- User data of items that no longer exist (counted), playlist members
  that match no imported item (counted).

## Steps

1. Stop Jellyfin, and back up its program data folder.
2. Create an empty PostgreSQL 19 database for Foxden; the import
   refuses a database that already has users, libraries or items.
3. Make the media reachable from this host. When a media folder is at a
   different path than Jellyfin saw it (a container's `/media`, say),
   pass `--map old=new` for each one. Jellyfin's program data folder is
   mapped already; a metadata folder set outside it (`MetadataPath`)
   needs its own `--map`. An item's id comes from its path, so media at
   a new path gets new ids (as a scan would give it; the summary says
   how many): watched state, playlists and edits carry over, but clients
   that remembered an item (a resume link, a download) must find it
   again. Keep the media at the paths Jellyfin used to avoid that.
4. See what will be imported:

   ```sh
   foxden import /path/to/jellyfin/config --map /media=/srv/media --dry-run
   ```

   The path is Jellyfin's program data folder: the container's
   `/config`, or `/var/lib/jellyfin` for the distribution packages, whose
   configuration lives in `/etc/jellyfin` (`--jellyfin-config-dir`).
5. Import, with the data folder, configuration folder and database this
   server will run with (`--datadir`/`JELLYFIN_DATA_DIR`,
   `--configdir`/`JELLYFIN_CONFIG_DIR`,
   `--database-url`/`DATABASE_URL`, as for the server itself):

   ```sh
   foxden import /path/to/jellyfin/config --map /media=/srv/media \
       --datadir /srv/foxden --database-url postgres://...
   ```

   The configuration files are read first, so one this server cannot
   read stops the import before anything is written. The database is
   written in one transaction, after the images are copied: on an error
   it keeps nothing, and the import can simply be run again (images
   already copied stay and are replaced). The configuration files are written last.
6. Start Foxden with the same folders and database. A library scan
   afterwards finds the imported items unchanged.

## Jellyfin's unstable builds

The unstable builds (Jellyfin's development line after 10.11, which
reports version 13.0.0) are imported too, up to the builds of late
December 2026. A database from a later build is refused with the
migrations the importer does not know; a newer Foxden may know them.
What differs from a 10.11 import:

- Playlist and collection members come from the `LinkedChildren` table
  those builds keep them in.
- The settings those builds changed come over as they are: they turn
  `EnableLegacyAuthorization` off, so a client that sends its token the
  old way (an `X-Emby-Token` or `X-MediaBrowser-Token` header, an
  `api_key` query, an `X-Emby-Authorization` header or the `Emby`
  scheme) is refused here as it was there. Set it to `true` in
  `system.toml` if an old client needs it.
- What only those builds keep (audio skip counts, the extra library
  views by type) has nothing to go to here and is left out.

