# Localization data

Copied from Jellyfin 10.11.11 (`Emby.Server.Implementations/Localization`)
by `scripts/import-localization.py`; do not edit by hand. Jellyfin's server
packages are GPL-3.0-only, like this project (ADR 0002).

- `iso6392.txt`: ISO 639-2 languages (`T|B|alpha-2|English name|French name`).
- `countries.json`: countries as `CountryInfo`.
- `ratings.json`: the `Ratings/*.json` rating systems, in file-name order.
- `options.json`: the UI languages of `GetLocalizationOptions`.
- `strings.json`: the server strings (`Core/*.json`), by resource name.
