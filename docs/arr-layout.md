# *arr file layout (ADR 0003)

What Sonarr/Radarr write next to the media, and the user's naming formats.
Sources: Sonarr/Radarr `develop` (`src/NzbDrone.Core/Extras/...`), checked
2026-11-18; the user's settings and file listings.

This page records what the *arr apps write. What Foxden reads of it is
decided by `foxden_library::metadata::local_images` (artwork, Jellyfin's
names), `foxden_naming::external_path_parser` (subtitles, Jellyfin's
rules) and the resolvers in `foxden_library::resolve`; where the two
differ, the tables below say so.

## Metadata files (Kodi/XBMC consumer)

| File | Writer | Source |
|---|---|---|
| `tvshow.nfo` (series folder) | Sonarr | `Extras/Metadata/Consumers/Xbmc/XbmcMetadata.cs:121,275` |
| `<episode file stem>.nfo` | Sonarr | `XbmcMetadata.cs` `GetEpisodeMetadataFilename` (`Path.ChangeExtension(path, "nfo")`) |
| `<movie file stem>.nfo`, or `movie.nfo` with "Use Movie Nfo" (default off) | Radarr | Radarr `XbmcMetadata.cs` `GetMovieMetadataFilename`; `XbmcMetadataSettings.cs:20` |
| `season.nfo` | not written by Sonarr; Jellyfin/Kodi convention, read if present | — |

## Images

| File | Writer | Source |
|---|---|---|
| `<type>.<ext>` in the series/movie folder: Sonarr `poster`, `banner`, `fanart` (+ any other cover type lowercased, e.g. `clearlogo`); Radarr `poster`, `banner`, `fanart`, `clearart`, `discart`, `keyart`, `landscape`, `logo`, `backdrop`, `clearlogo`. Foxden reads all but `keyart` | both | Sonarr `XbmcMetadata.cs:45,483-491`; Radarr `XbmcMetadata.cs:52,463-471` |
| `seasonNN-<type>.jpg`, `season-specials-<type>.jpg` (season 0), `season-all-<type>.jpg` (Sonarr reads it, never writes it; Foxden does not read it) | Sonarr | `XbmcMetadata.cs:46,494-506` |
| `<episode file stem>-thumb.jpg` | Sonarr | `XbmcMetadata.cs:47,514-517` |
| `<movie file stem>-<type>.<ext>` (`thumb`, `poster`, ... as above) | Radarr detects these | Radarr `XbmcMetadata.cs:53` |

## Subtitles

`<video stem>[.<title>[ - <copy>] | .<copy>][.<2-letter ISO 639-1>][.<tags>].<ext>`,
tags from `forced`, `foreign`, `default`, `cc`, `psdh`, `sdh` joined with `.`
(Sonarr `Extras/Subtitles/SubtitleService.cs:241-275`; the reader regexes in
`Parser/LanguageParser.cs:34-38` also accept 3-letter codes and `-_ ` separators).
Foxden reads them with Jellyfin's rules: `default`, `forced`/`foreign`
and `cc`/`hi`/`sdh` are flags, but `psdh` is not one and becomes part of
the title.

## Extras (convention, not written by *arr)

Folders (case-insensitive) → `ExtraType`, from Jellyfin `NamingOptions.cs`:
`trailers` Trailer, `backdrops` ThemeVideo, `theme-music` ThemeSong,
`behind the scenes` BehindTheScenes, `deleted scenes` DeletedScene,
`interviews` Interview, `scenes` Scene, `samples` Sample, `shorts` Short,
`featurettes` Featurette, `clips` Clip, `extras`/`extra`/`other` Unknown.
Files: `trailer.<video>` Trailer, `sample.<video>` Sample, `theme.<audio>`
ThemeSong (names ignoring case). A video whose stem ends with one of
Jellyfin's suffixes (`ExtraRuleType.Suffix`; digits after it are
allowed, `-trailer2`; case ignored) is an extra too: `-trailer`,
`.trailer`, `_trailer`, `- trailer` Trailer; `-sample`, `.sample`,
`_sample`, `- sample` Sample; `-scene` Scene, `-clip` Clip, `-interview`
Interview, `-behindthescenes` BehindTheScenes, `-deleted`/`-deletedscene`
DeletedScene, `-featurette` Featurette, `-short` Short, `-extra`/`-other`
Unknown. So `Movie (2020)-trailer.mkv` beside `Movie (2020).mkv` is the
movie's trailer, not a second movie, and a version named ` - Trailer` or
` - Sample` (ADR 0080) is an extra. Extras are collected from a movie's
own folder and a series folder only; in a mixed folder such files are
neither movies nor extras, and a home videos library leaves them out
(as Jellyfin does: `Party-clip.mp4` is no home video).

The resolvers skip a file named exactly `theme.<audio>` (Jellyfin's
`CoreResolutionIgnoreRule` compares the stem ordinally): `Theme.mp3` in
an album folder is a track.

Theme songs and videos come only from these files: Jellyfin downloads
none, and neither does Foxden. Denkeeper writes them (`theme.mp3` in
the series folder, with the NFOs and artwork); a Foxden provider is
left until it proves needed (user decision 2026-12-16).

## Versions (Denkeeper, ADR 0080)

Denkeeper keeps extra versions of a movie or series (its D186) in the
main file's folder, named as the main file with ` - {name}` before the
extension: `Movie (2020) - 2160p.mkv` beside `Movie (2020).mkv`,
`Show - S01E01 - Pilot - Dub.mkv` beside `Show - S01E01 - Pilot.mkv`.
Names are 1 to 32 letters, digits, spaces and `+ - . _ ( )`. Versions
get no NFO, artwork or extras; their subtitles take the version file's
stem (`Movie (2020) - 2160p.en.srt`). Foxden takes any video so named
beside another video as its version, by hand-named files too; the
shortest stem it extends is the main file.

## The user's naming formats

Sonarr (Settings → Media Management):
- Standard episode: `S{season:00}E{episode:00} {Episode Title}` →
  `S01E01 Episode Title.mkv`; multi-episode `S01E01-E03 Episode Title`
  (prefixed range). The series title is not in the file name; it comes from
  the series folder.
- Daily episode: `{Series Title} {Air-Date} {Episode Title}` →
  `The Series Title's! 2013-10-30 Episode Title.mkv`.
- Anime episode: same as standard.
- Season folder: `Season {season:00}` → `Season 01`.
- Series and specials folder formats: not given; assumed Sonarr defaults
  (`{Series Title}`, `Specials`).

Radarr (from a real listing): folder and file `{Movie Title} ({Release Year})`,
e.g. `Ant-Man and the Wasp (2018)/Ant-Man and the Wasp (2018).mkv`, with
`<file stem>.nfo`, `poster.jpg`, `fanart.jpg` beside it. Colons in titles are
replaced (`Ant-Man and the Wasp - Quantumania (2023)`), so a file-name title
is only an approximation of the NFO title.

## No-NFO fallback (foxden-naming)

Used only when no NFO exists; an NFO always wins.
- Episode file stem: `S<season>E<episode>` anywhere after a separator, with
  any Sonarr multi-episode style after it (`-E03`, `E02`, `-03`; the last
  number is the ending episode); the rest is the episode title. Else a
  daily `YYYY-MM-DD` (also `.`/space separated) air date.
- Season folder: `Season NN` (separators optional) or `Specials` → 0.
  Episodes must be in one (at any depth): videos elsewhere in a series
  folder are skipped, with a warning in the log.
- Series folder, movie folder and movie file: `Title (YYYY)`; the title is
  only approximate (colon replacement).
- Provider ID tags in any of these names: `{tvdb-…}`, `{tmdb-…}`,
  `{imdb-…}`, `[tvdbid-…]`, `[tmdbid-…]`, `[imdbid-…]`.

Fixtures: `testdata/nfo/sonarr-*.nfo`, `testdata/nfo/radarr-movie.nfo`.
