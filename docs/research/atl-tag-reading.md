# ATL 7.9 tag reading (research notes for P6.4b)

Sources (clone ATL with `git clone --depth 1 --branch 7.09 https://github.com/Zeugma440/atldotnet .agent-tmp/atl`):
- reference/server/MediaBrowser.Providers/MediaInfo/AudioFileProber.cs
  (FetchDataFromTags, lines 160-460; helpers 480-592). Confirmed read.
- ATL 7.09 (= z440.atl.core 7.9.0, Directory.Packages.props:91) cloned at
  .agent-tmp/atl (github.com/Zeugma440/atldotnet tag 7.09).

Confirmed from AudioFileProber:
- ATL settings: DisplayValueSeparator = '\u001F' (multi-values joined
  with it), UseFileNameWhenNoTitle=false, ID3v2_separatev2v3Values=false.
- Title/Album: ATL value else ffprobe MediaInfo (Name/Album), trimmed,
  truncated at '\0'. Year/Track/Disc: ATL when non-null and != 0, else
  MediaInfo ProductionYear/IndexNumber/ParentIndexNumber.
- People (if not locked Cast): album artists = ALBUMARTISTS additional
  field (if PreferNonstandardArtistsTag) else AlbumArtist split on '\u001F';
  custom delimiters split (SplitWithCustomDelimiter with whitelist,
  DistinctNames); AddPerson AlbumArtist. Same for performers (ARTISTS /
  Artist) as PersonKind.Artist; composers (Composer split) as Composer.
  Artists = performers (ReplaceAll && non-empty, or when audio has none).
  AlbumArtists = album artists, falling back to performers.
- Name unless locked; Album/Index/ParentIndex (replace or ??=).
- PremiereDate = track.Date when present; Year -> ProductionYear and, if
  no PremiereDate, Jan 1 of year.
- Genres (not locked): Genre split '\u001F', distinct ignore case, custom
  delimiters, trimmed, distinct; set when ReplaceAll or audio has none.
- REPLAYGAIN_TRACK_GAIN additional field: strip "db" suffix, float ->
  NormalizationGain.
- MusicBrainz ids from additional fields, first key then second:
  MUSICBRAINZ_ARTISTID / "MusicBrainz Artist Id" (Artist);
  MUSICBRAINZ_ALBUMARTISTID / "MusicBrainz Album Artist Id";
  MUSICBRAINZ_ALBUMID / "MusicBrainz Album Id";
  MUSICBRAINZ_RELEASEGROUPID / "MusicBrainz Release Group Id";
  MUSICBRAINZ_RELEASETRACKID / "MusicBrainz Release Track Id" (Track);
  MUSICBRAINZ_TRACKID / "MusicBrainz Track Id" (Recording, no first-id
  split) else UFID "owner\0id" with owner containing musicbrainz.org.
  First id = split '\u001F' first, then custom delimiters.
  Additional field lookup: exact key, then "track." + lower(key with
  spaces -> '_') (Matroska style).
- Lyrics: first synchronized non-SRT (FormatSynch -> LRC) else first
  unsynchronized/other; saved as .lrc when the audio has no lyric stream.

Confirmed from ATL:
- Default tag priority (MetaDataIOFactory.cs:78-83): ID3v2, APE, NATIVE,
  ID3v1. CrossMetadataReader: for each string field the first reader with
  a non-empty value wins; AdditionalFields merged, first reader's key wins.
- Track.Year = Date.Year; Track.TrackNumber = ParseFirstIntegerPart of
  TrackNumberStr.

Still to learn (inferred only, not confirmed):
- Per-format field maps: ID3v2 frames (TPE1, TPE2, TCOM, TCON, TDRC/TYER,
  TRCK, TPOS, TXXX naming in AdditionalFields, UFID), Vorbis comments
  (FLAC/Ogg), MP4 ilst (----:com.apple.iTunes:NAME -> key?), APE, MKA.
- How multi-values are produced per format (ID3v2.4 null-separated,
  repeated Vorbis fields) and joined with the separator.
- Date parsing in TagData/Utils (TryExtractDateTimeFromDigits).
- ID3v1 genre/track handling; MetadataFormats ShortName "ID3v1".

Design idea (needs an ADR before coding): build an "ATL view" from raw
tag frames using foxden-probe's own ID3v2/Vorbis/MP4/Matroska readers
(ADR 0009 reasoning: parity needs raw access) instead of lofty, whose
ItemKey mapping differs from ATL's. PLAN P6.4 says "via lofty"; that is
not a section-1 fixed decision.

ID3v2 (ATL AudioData/IO/ID3v2.cs), confirmed:
- v2.3 map (line 184+): TIT2 title, TPE1 artist, TPE2 album artist,
  TPE3 conductor, TALB album, TRCK track(+total), TPOS disc(+total),
  TYER year, TDAT day-month, TDRC recording date (also in 2.3), TIME,
  TCOM composer, TCON genre, TEXT lyricist; v2.2 equivalents line 152+;
  v2.4 map line 228+ (to read).
- Multi-value v2.3 fields (line 129): TP1 TCM TXT TLA TOA TOL TCOM TEXT
  TOLY TOPE TPE1.
- TXXX (line 893): key = description (first '\0' part), value = remaining
  parts joined with the separator ('\u001F' in Jellyfin); BOM chars
  removed for UTF-16. Unmapped frames go to AdditionalFields keyed by
  frame id (MetaDataIO.SetMetaField line 357; readAllMetaFrames).
- Track/disc: TrackUtils.ExtractTrackNumberStr (to read).
- v2.4 map: TIT2 TPE1 TPE2 TPE3 TOPE TALB TOAL TRCK TPOS TDRC (date)
  COMM TCOM POPM TCON TCOP TPUB TDRL (publishing) TSOA TSO2 TSOP TSOT TIT1
  MVNM TDES TBPM TENC TDOR (orig release) TSSE TEXT TIPL. No TYER in 2.4.
- Multi-values (ID3v2.cs ~1015): v2.4: every T* frame split on '\0'
  (VALUE_SEPARATOR_24), trimmed, empties dropped, joined with the
  separator. v2.2/2.3: only multipleValuev23Fields and only when
  ID3v2_separatev2v3Values, which Jellyfin sets false: so v2.3 "A/B" in
  TPE1 stays one value "A/B" (Jellyfin then splits only with custom
  delimiters).
- ExtractTrackNumberStr (AudioData/Utils/TrackUtils.cs:72): trim, cut at
  '/', trim. Track.TrackNumber = Utils.ParseFirstIntegerPart (to read).

Dates (Entities/MetadataHolder.cs:130-200, Utils.cs:273), confirmed:
- Date: RECORDING_DATE values (split by separator, longest first) via
  DateTime.TryParse (current culture, local); else YEAR(4)+DAYMONTH(ddMM)
  [+TIME HHmm[ss]]; else TryExtractDateTimeFromDigits(year) or of the
  date values: digits only, length 4 (Jan 1), 6 (yyyyMM), 8 (yyyyMMdd).
  Vorbis DATE is RECORDING_DATE_OR_YEAR: <5 chars -> year, else date.
- IsDateYearOnly -> Track.Year setter -> Date = Jan 1 of year.
- Settings.NullAbsentValues = false: a missing date is DateTime.MinValue,
  not null, so `track.Date.HasValue` is always true and Jellyfin sets
  PremiereDate = 0001-01-01 for tracks without a date (and then never
  applies the Jan-1-of-year fallback). Candidate ADR 0012 fix: treat
  MinValue as absent.
- Track.Year = Date.Year, or 0 when absent; TrackNumber =
  ParseFirstIntegerPart(TrackNumberStr) (first run of digits; > int.Max
  -> 0; none -> 0 when NullAbsentValues false).

Vorbis (AudioData/IO/VorbisTag.cs), confirmed:
- Keys uppercased (line 130, 376). Map line 49-83: ARTIST, TITLE, ALBUM,
  DATE (date-or-year), GENRE, COMPOSER, TRACKNUMBER, TRACKTOTAL/
  TOTALTRACKS, DISCNUMBER, DISCTOTAL/TOTALDISCS, COMMENT, ALBUMARTIST,
  CONDUCTOR, LYRICS, LYRICIST, ... Repeated fields joined with the
  separator (line 296, 313), also for additional fields.
- Additional field keys are the uppercased names (MUSICBRAINZ_ALBUMID,
  ARTISTS, REPLAYGAIN_TRACK_GAIN...).

MP4 (AudioData/IO/MP4.cs), confirmed:
- Map line 65-104: ©nam/titl title, ©alb album, ©ART/©art artist, aART
  album artist, ©day date-or-year, ©gen/gnre genre, trkn track(+total),
  disk disc(+total), ©wrt composer, ©lyr lyrics, ©con/CONDUCTOR, LYRICIST.
- Freeform `----` (line 1451): key = the `name` atom (Latin-1), prefixed
  "mean:" only when the namespace is not com.apple.iTunes; so
  "----:com.apple.iTunes:MusicBrainz Album Id" -> key
  "MusicBrainz Album Id". Consecutive atoms with the same key, and
  several data atoms, are joined with the separator.

APE (APEtag.cs), confirmed: keys uppercased (\0 removed, trimmed);
TITLE ARTIST ALBUM TRACK YEAR GENRE COMPOSER DISCNUMBER/DISC ALBUMARTIST/
"ALBUM ARTIST" CONDUCTOR LYRICS LYRICIST... Unmapped keys uppercased in
AdditionalFields.
MKA (MKA.cs), confirmed: SimpleTag names become "<target>.<lowercased
name>" with target from TargetTypeValue (track=30, album=50...): e.g.
track.title, track.artist, album.title, album.artist, track.part_number,
album.part_number, track.genre, album.date_recorded (RECORDING_DATE).
Unmapped -> AdditionalFields "track.musicbrainz_albumid" etc., which is
why AudioFileProber falls back to "track." + lower(key, ' ' -> '_').
Tag priority per format: MP4 [NATIVE, APE, ID3V1]; FLAC [NATIVE, ID3V2];
AAC(ADTS) [ID3V2, APE, NATIVE, ID3V1]; default factory order ID3V2, APE,
NATIVE, ID3V1 (the cross reader uses the factory order filtered by what
exists).

Raw input (P6.4b1): `foxden_probe::RawTags`. ffmpeg-written fixtures use
ID3v2.3 plus an ID3v1 tag, and lowercase Vorbis names; ATL uppercases
Vorbis/APE names itself.

Implemented in P6.4b2 (`crates/foxden-library/src/metadata/audio_tags`).
Approximations: `DateTime.TryParse` uses `foxden_core::dotnet_date`
(ISO/invariant forms, assumed UTC; ATL parses in the server's culture
and time zone); `LyricsInfo.Parse` (LRC/SRT detection in text lyrics) is
left to P6.4b3; COMM, PRIV, WXXX, GEOB, POPM and chapter frames are
skipped (Jellyfin reads none of them).

P6.4b3 (`audio_tag_reader.rs`, `embedded_lyrics.rs`) ports
`FetchDataFromTags`; the replace-or-fill rules are left to P6.6.
