# 0080. A movie's or an episode's versions by file name

Replaces ADR 0017.

## Context

ADR 0017 dropped multiple versions: Sonarr and Radarr keep one file per
episode or movie. Denkeeper, the *arr manager Foxden is paired with,
now keeps extra versions of a series or movie (a 2160p copy beside a
1080p one, a dub beside the original; its decision D186). A version's
file sits in the main file's folder, named as the main file with
` - {name}` before the extension (`Movie (2020) - 2160p.mkv`,
`Show - S01E01 - Pilot - Dub.mkv`), the ending Plex and Jellyfin group a
movie's versions by. Versions get no NFO, artwork or extras of their
own. Without support each such file became a movie or episode of its
own, and a movie folder holding one lost its `movie.nfo` and extras (a
folder of several movies).

Jellyfin 10.11 groups a movie folder's files whose names start with the
folder's name (`VideoListResolver`), keeps each other version as a
`Video` item of its own (its `PrimaryVersionId` the main item), and
lists every version as a media source of the main item: the source's
`Id` is the version item's id, its `Name` the file name after the main
part. Episodes are grouped only by `MergeVersions`.

## Decision

- **The rule** (`foxden_naming::versions`): a video whose stem is
  another video's stem in the same folder (any letter case) followed by
  ` - ` and a name is a version of that one; of several such stems the
  shortest is the main file, so each group has one main file. Movies
  (in their own folder or a folder of several) and episodes (per season
  folder) follow it; music videos and home videos do not
  (`Artist - Song - Live` is a song of its own). Among movies, a name
  ending in a year beside one without (`Mission Impossible - Fallout
  (2018)` beside `Mission Impossible`) is another movie, as Jellyfin
  groups only videos of one year. A version whose main file is missing
  is a movie or episode of its own, as before. The
  folder-name rule of Jellyfin is not used: Denkeeper's main file is
  named by its naming format, not after the folder.
- **Storage.** A version is a `Video` item owned by the main item
  (`owner_id`), with no parent and no extra type (`Item::is_version`),
  its id Jellyfin's for a `Video` at its path, named after its ending
  (`2160p`). It is probed, has its own streams, sidecar subtitles
  (`Movie (2020) - 2160p.en.srt`), chapters, keyframes, trickplay and
  attachments, like any video item. Its metadata, images and user data
  are the main item's: embedded tags do not rename it. Lists never show
  it (owned items are left out of them, as extras are); a request for
  it by id passes only when its owner is visible to the user, since its
  own ratings and tags are empty.
- **The wire.** `MediaSources` (DTOs, `PlaybackInfo`) lists the main
  file first, then the versions, widest first, then by path: Denkeeper's
  main version is the one chosen there, so it stays the default.
  `PlaybackInfo` with a device profile still sorts direct play first
  (`SortMediaSources`). `MediaSourceCount` is sent when it is not 1.
  `mediaSourceId` chooses the version for streams, HLS (its own
  keyframes), subtitles, attachments, trickplay and the session's
  now-playing streams; the end-credits mark (ADR 0027) uses the chapters
  of the version played. A playlist file naming a version's file gives
  the main item.
- **Unchanged.** `MergeVersions` is still refused (with how to name a
  version's file instead); `DELETE AlternateSources` still changes
  nothing (it unlinks merged versions, which never exist, and leaves
  those found by name, as Jellyfin's does); `AdditionalParts` is empty
  (no multi-part files, ADR 0003). Media segments, the item's image
  extraction and `Path`, `Container`, `Width`/`Height` in DTOs are the
  main file's.
- **Deleting** media is refused (ADR 0070, 2026-12-25): no file of an
  item or its versions is deleted by the server (this ADR first deleted
  the versions' files with their sidecars).
- **The web client** lists the versions above the player as links to
  the item's page with `?version=`; the player then asks for that
  source and shows its trickplay and chapters. Cards show the number of
  versions (jellyfin-web's `mediaSourceIndicator`).

## Consequences

Libraries managed by Denkeeper show one movie or episode per item with
its versions to choose from, in every Jellyfin client. A hand-named
file that happens to extend another video's name by ` - something` in
the same folder becomes a version of it. Resume points and played
state are shared by an item's versions; a version cut differently
(a director's cut) still shares the main item's run time for the
resume thresholds and its media segments.
