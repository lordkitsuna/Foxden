# 0022. Character sets of sidecar subtitles: chardetng

## Context

Jellyfin 10.11 runs `CharsetDetector.DetectFromStreamAsync` (UTF.Unknown
2.6, a C# port of Mozilla's old universalchardet) on every external text
subtitle it serves, and when it detects an encoding, decodes the file
with it and sends UTF-8 (`SubtitleEncoder.GetSubtitleStream`); otherwise
the bytes go out as they are. PLAN P11.5c left the choice between
porting UTF.Unknown's probers and using a Rust detector.

## Decision

Use `chardetng` (Mozilla's detector in Firefox since 2020, Apache-2.0 OR
MIT) with `encoding_rs` (its decoders), in foxden-media
`subtitles::text_encoding::to_utf8`:

- a byte order mark (UTF-8, UTF-16 LE/BE) decides and is dropped;
- valid UTF-8 is sent as it is (UTF.Unknown reports UTF-8 or ASCII for
  such files, and re-encoding changes nothing);
- anything else is decoded from chardetng's guess and sent as UTF-8.

PGS sidecars are not run through the detector (Jellyfin does, and can
mangle the binary data when it guesses a text encoding).

## Consequences

The answers keep Jellyfin's shape (UTF-8 text). A port of UTF.Unknown
would have meant tens of thousands of lines of frequency tables;
chardetng is small and better on short legacy text, so the guess can
differ from Jellyfin's only on files where the two detectors disagree,
which are the files universalchardet tends to get wrong. chardetng does
not detect UTF-16 without a byte order mark (neither does universalchardet
reliably). Phase 12 passes the same guess to ffmpeg as `-sub_charenc`
(`GetSubtitleFileCharacterSet`) where ffmpeg reads a sidecar.

## Notes
- P12.4b2: burning in a sidecar text subtitle passes its character set to
  ffmpeg (`charenc`, Jellyfin's `GetSubtitleFileCharacterSet`), detected
  with chardetng (`text_encoding::character_set`): a byte order mark
  decides, valid UTF-8 is `UTF-8`, UTF-16 gives none for `.ass`, `.ssa`
  and `.srt` as in Jellyfin, and the WHATWG names iconv spells otherwise
  are mapped (`ISO-8859-8-I`, `x-mac-cyrillic`).
