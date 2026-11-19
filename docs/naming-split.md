# Naming port split (Phase 2) — superseded

> Superseded by ADR 0003 (*arr naming instead of an Emby.Naming port).
> Kept as the inventory of Emby.Naming for reference.

Inventory of `reference/server/Emby.Naming/` (39 source files, ~3950 lines) and
`reference/server/tests/Jellyfin.Naming.Tests/` (28 test files, ~3100 lines),
scouted in P0.1. The plan rule is ≤ ~600 non-test C# lines per sub-step.

## Source files (non-test)

| File | Lines | Public surface |
|---|---|---|
| Audio/AlbumParser.cs | 70 | `IsMultiPart` |
| Audio/AudioFileParser.cs | 25 | `IsAudioFile` |
| AudioBook/AudioBookFileInfo.cs | 77 | ctor, `CompareTo`, Path/Container/PartNumber/ChapterNumber |
| AudioBook/AudioBookFilePathParser.cs | 67 | `Parse` |
| AudioBook/AudioBookFilePathParserResult.cs | 18 | result type |
| AudioBook/AudioBookInfo.cs | 56 | Name/Year/Files/Extras/AlternateVersions |
| AudioBook/AudioBookListResolver.cs | 150 | `Resolve` |
| AudioBook/AudioBookNameParser.cs | 67 | `Parse` |
| AudioBook/AudioBookNameParserResult.cs | 18 | result type |
| AudioBook/AudioBookResolver.cs | 56 | `Resolve` |
| Common/EpisodeExpression.cs | 70 | ctor, Expression/IsByDate/IsOptimistic/IsNamed/SupportsAbsoluteEpisodeNumbers/DateTimeFormats/Regex |
| Common/MediaType.cs | 23 | enum: Audio, Video, Photo, Subtitle, Series, ExternalPath, Collection, Unknown |
| Common/NamingOptions.cs | 913 | all extension/flag/regex tables, `Compile()` |
| ExternalFiles/ExternalPathParser.cs | 133 | `ParseFile` |
| ExternalFiles/ExternalPathParserResult.cs | 59 | result type |
| TV/EpisodeInfo.cs | 94 | Path/Container/SeriesName/Format3D/Is3D/IsStub/StubType/SeasonNumber/EpisodeNumber/EndingEpisodeNumber/Year/Month/Day/IsByDate |
| TV/EpisodePathParser.cs | 242 | `Parse` |
| TV/EpisodePathParserResult.cs | 54 | result type |
| TV/EpisodeResolver.cs | 93 | `Resolve` |
| TV/SeasonPathParser.cs | 174 | `Parse` |
| TV/SeasonPathParserResult.cs | 26 | result type |
| TV/SeriesInfo.cs | 29 | result type |
| TV/SeriesPathParser.cs | 60 | `Parse` |
| TV/SeriesPathParserResult.cs | 19 | result type |
| TV/SeriesResolver.cs | 50 | `Resolve` |
| TV/TvParserHelpers.cs | 44 | `TryParseSeriesStatus` |
| Video/CleanDateTimeParser.cs | 55 | `Clean` |
| Video/CleanDateTimeResult.cs | 31 | result type |
| Video/CleanStringParser.cs | 55 | `TryClean` |
| Video/ExtraResult.cs | 22 | result type |
| Video/ExtraRule.cs | 46 | Token/ExtraType/RuleType/MediaType |
| Video/ExtraRuleType.cs | 28 | enum |
| Video/FileStack.cs | 56 | Name/Files/IsDirectoryStack, `ContainsFile` |
| Video/FileStackRule.cs | 48 | Token/StackType |
| Video/Format3DParser.cs | 81 | `Parse` |
| Video/Format3DResult.cs | 31 | result type |
| Video/Format3DRule.cs | 31 | Token/RuleType |
| Video/StackResolver.cs | 156 | `ResolveDirectories/ResolveFiles/ResolveAudioBooks/Resolve`, nested `StackMetadata` |
| Video/StubResolver.cs | 50 | `TryResolveFile` |
| Video/StubTypeRule.cs | 31 | Token/StubType |
| Video/VideoFileInfo.cs | 120 | Path/Container/Name/Year/ExtraType/ExtraRule/Format3D/Is3D/IsStub/StubType/IsDirectory, `ToString` |
| Video/VideoInfo.cs | 53 | Name/Year/Files/AlternateVersions/ExtraType |
| Video/VideoListResolver.cs | 214 | `Resolve` |
| Video/VideoResolver.cs | 160 | `ResolveDirectory/ResolveFile/Resolve/IsVideoFile/IsStubFile/TryCleanString/CleanDateTime` |

## Test files

| File | Lines | Facts | Theories | InlineData rows | Tests |
|---|---|---|---|---|---|
| AudioBook/AudioBookFileInfoTests.cs | 30 | 3 | 0 | 0 | AudioBookFileInfo |
| AudioBook/AudioBookListResolverTests.cs | 272 | 7 | 0 | 0 | AudioBookListResolver |
| AudioBook/AudioBookResolverTests.cs | 65 | 2 | 1 | 0 | AudioBookResolver |
| Common/NamingOptionsTest.cs | 33 | 2 | 0 | 0 | NamingOptions |
| ExternalFiles/ExternalPathParserTests.cs | 121 | 0 | 0 | 45 | ExternalPathParser |
| Music/MultiDiscAlbumTests.cs | 50 | 0 | 0 | 31 | AlbumParser |
| TV/AbsoluteEpisodeNumberTests.cs | 26 | 0 | 0 | 7 | EpisodePathParser/EpisodeResolver |
| TV/DailyEpisodeTests.cs | 32 | 0 | 0 | 8 | EpisodePathParser/EpisodeResolver |
| TV/EpisodeNumberTests.cs | 96 | 0 | 0 | 75 | EpisodePathParser/EpisodeResolver |
| TV/EpisodeNumberWithoutSeasonTests.cs | 34 | 0 | 0 | 14 | EpisodePathParser/EpisodeResolver |
| TV/EpisodePathParserTest.cs | 104 | 4 | 2 | 29 | EpisodePathParser |
| TV/MultiEpisodeTests.cs | 79 | 0 | 0 | 57 | EpisodePathParser/EpisodeResolver |
| TV/SeasonNumberTests.cs | 64 | 0 | 0 | 45 | SeasonPathParser |
| TV/SeasonPathParserTests.cs | 86 | 0 | 0 | 68 | SeasonPathParser |
| TV/SeriesPathParserTest.cs | 29 | 0 | 0 | 9 | SeriesPathParser |
| TV/SeriesResolverTests.cs | 29 | 0 | 0 | 10 | SeriesResolver |
| TV/SimpleEpisodeTests.cs | 49 | 0 | 0 | 18 | EpisodePathParser/EpisodeResolver |
| TV/TvParserHelpersTest.cs | 31 | 0 | 2 | 7 | TvParserHelpers |
| Video/CleanDateTimeTests.cs | 66 | 0 | 1 | 43 | CleanDateTimeParser |
| Video/CleanStringTests.cs | 53 | 0 | 2 | 28 | CleanStringParser |
| Video/ExtraTests.cs | 168 | 5 | 5 | 31 | ExtraRuleResolver |
| Video/Format3DTests.cs | 74 | 3 | 0 | 0 | Format3DParser |
| Video/MultiVersionTests.cs | 439 | 20 | 0 | 0 | VideoResolver |
| Video/StackTests.cs | 403 | 22 | 0 | 0 | StackResolver, FileStack |
| Video/StubTests.cs | 53 | 2 | 0 | 0 | StubResolver |
| Video/VideoListResolverTests.cs | 417 | 21 | 0 | 0 | VideoListResolver |
| Video/VideoResolverTests.cs | 194 | 2 | 1 | 0 | VideoResolver |

## Why the original P2.1–P2.5 did not work

Original grouping: P2.1 Common = 1006 lines (NamingOptions alone is 913),
P2.4 TV = 663, P2.5 Audio/AudioBook/ExternalFiles = 751 — all over the ~600
rule. It also omitted the model/result classes.

## Final split (PLAN.md Phase 2)

| Sub-step | Files | Non-test lines |
|---|---|---|
| P2.1 Common I | MediaType, EpisodeExpression | 93 |
| P2.2 Common II | NamingOptions (data tables; the one oversized sub-step, ~913 lines, mostly string tables + `Compile`) | 913 |
| P2.3 Video part 1 | CleanDateTimeParser+Result, CleanStringParser, Format3DParser+Result+Rule, StubResolver+StubTypeRule, ExtraRuleResolver+ExtraRule+ExtraResult+ExtraRuleType | 530 |
| P2.4 Video part 2 | VideoResolver, VideoFileInfo, VideoInfo, FileStackRule | 381 |
| P2.5 Video part 3 | StackResolver, VideoListResolver, FileStack | 426 |
| P2.6 TV part 1 | EpisodePathParser+Result, EpisodeResolver, EpisodeInfo, TvParserHelpers | 527 |
| P2.7 TV part 2 | SeasonPathParser+Result, SeriesPathParser+Result, SeriesResolver, SeriesInfo | 358 |
| P2.8 Audio + AudioBook | AlbumParser, AudioFileParser, AudioBookFileInfo/Info, AudioBook{FilePath,Name}Parser+Results, AudioBookListResolver, AudioBookResolver | 608 |
| P2.9 ExternalFiles | ExternalPathParser+Result | 192 |

Revised after the P0.1 review: `NamingOptions` is built from `ExtraRule`,
`StubTypeRule`, `Format3DRule`, `FileStackRule` and `EpisodeExpression`, so
those types moved into P2.1 and `NamingOptions` follows in P2.2. PLAN.md
Phase 2 is authoritative.
