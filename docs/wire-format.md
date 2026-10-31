# Wire format (Jellyfin 10.11.11)

Everything a client can observe. All facts cite the reference source.

## JSON settings

`JsonDefaults` registers one shared options instance; Pascal and Camel differ
only in naming policy.

- `ReadCommentHandling = Disallow` — `reference/server/src/Jellyfin.Extensions/Json/JsonDefaults.cs:31`
- `WriteIndented = false` — `JsonDefaults.cs:32`
- `DefaultIgnoreCondition = WhenWritingNull` — `JsonDefaults.cs:33`
- `NumberHandling = AllowReadingFromString` — `JsonDefaults.cs:34`
- Pascal: `PropertyNamingPolicy = null` — `JsonDefaults.cs:52`; Camel: `CamelCase` — `JsonDefaults.cs:57`
- Converters registered on all three: Guid, NullableGuid, Version, FlagEnum (factory), DefaultStringEnum (factory), StringEnum, NullableStruct (factory), DateTime, String — `JsonDefaults.cs:37-46`

## Converters

| Type | Written as | Read accepts | Source |
|---|---|---|---|
| `Guid` | string, 32 hex, no dashes (`ToString("N")`) | any `Guid.Parse`-able string; null → `Guid.Empty` | `Converters/JsonGuidConverter.cs:16-28` |
| `Guid?` | null or as `Guid` | same | `Converters/JsonNullableGuidConverter.cs:21-28` |
| `DateTime` | ms==0: `yyyy-MM-dd'T'HH:mm:ss.fffffffZ` (7 fractional digits, `Z`); else ISO 8601 round-trip (`WriteStringValue(value)`) | `reader.GetDateTime()` | `Converters/JsonDateTimeConverter.cs:25-33` |
| `Version` | `ToString()` ("1.2.3") | `new Version(string)` | `Converters/JsonVersionConverter.cs:21` |
| string enums | enum name string | enum name; `[DefaultValue]` on null | `Converters/JsonStringEnumConverter.cs`, `JsonDefaultStringEnumConverter.cs:13-22` |
| `[Flags]` enums | JSON array of name strings | not implemented (throws) | `Converters/JsonFlagEnumConverter.cs:25-34` |
| nullable struct | inner value or null | value; empty string → null | `Converters/JsonNullableStructConverter.cs:12-28` |
| bool (string) | JSON bool | `"true"`/`"false"` (case-insens.) or JSON bool | `Converters/JsonBoolStringConverter.cs:13-32` |
| bool (number) | JSON bool | int 0/1 or JSON bool | `Converters/JsonBoolNumberConverter.cs:11-27` |
| comma/pipe lists | JSON array | comma- or pipe-delimited string, or array | `Converters/JsonCommaDelimitedCollectionConverter.cs:7-73`, `JsonPipeDelimitedCollectionConverter.cs:7-73` |

## IDs, ticks, dates

- Item ID = `new Guid(MD5(UTF-16LE bytes of (Type.FullName + key)))`; `key` is the path, with paths under the program-data root made relative and `\`-separated first. `reference/server/Emby.Server.Implementations/Library/LibraryManager.cs:631-658`, `reference/server/MediaBrowser.Common/Extensions/BaseExtensions.cs:30-34`.
- The key is lowercased **only** when `EnableCaseSensitiveItemIds` is false; the default is **true** (`reference/server/MediaBrowser.Model/Configuration/ServerConfiguration.cs:89`), so by default the path keeps its case.
- Byte order: .NET `new Guid(byte[16])` reads the first 4-2-2 bytes little-endian, so `ToString("N")` is not the MD5 hex. In Rust use `Uuid::from_bytes_le(md5)`. Test vector: key `MediaBrowser.Controller.Entities.Movies.Movie/media/movies/x.mkv` → MD5 `e3b04522a3f64af8b38468bde2350d2e` → item ID `2245b0e3f6a3f84ab38468bde2350d2e`.
- GUIDs on the wire are 32 lowercase hex, no dashes (see table).
- Ticks: `i64` in units of 100 ns (PLAN.md, P1.5).

## Password hash

PHC-like string `$<id>$<params>$<hex salt>$<hex hash>` — `reference/server/MediaBrowser.Model/Cryptography/PasswordHash.cs:11,190-210`. Default: `PBKDF2-SHA512`, iterations 210000, salt 16 bytes, hash 64 bytes — `Cryptography/Constants.cs:11-21`, `Emby.Server.Implementations/Cryptography/CryptographyProvider.cs:16-34`. Legacy `PBKDF2` (SHA-1, 32-byte) hashes must verify.
