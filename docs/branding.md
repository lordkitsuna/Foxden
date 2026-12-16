# Branding

Foxden's name, colours and the images it ships (ADR 0069). The user's
Sonarr rewrite, Denkeeper, shares the theme.

## Names

- **Foxden**: the product, in prose and in the web client.
- `foxden`: the program, its commands, folders and packages
  (`foxden import`, `$XDG_DATA_HOME/foxden`, crates `foxden-*`).
- **Foxden Web**: the web client's name towards the API.
- Jellyfin's own names stay where clients or Jellyfin's data need them
  (ADR 0069 lists them).
- The web client's strings come from jellyfin-web's translations;
  `scripts/gen-web-strings.py` turns the word "Jellyfin" in them into
  "Foxden" (the welcome heading, help texts), in every language.

## Colours: the "Ember" theme

The default (and so far only) theme, in `crates/foxden-web/assets/theme.css`:
fox orange and amber on a warm near-black, with cream text.

| Variable | Value | Use | Contrast |
|---|---|---|---|
| `--bg` | `#120e0b` | page background ("burrow") | |
| `--bg-raised` | `#1c1612` | cards, menus, dialogs | |
| `--bg-hover` | `#271e18` | hovered rows and buttons | |
| `--line` | `#3a2d24` | borders, separators | |
| `--fg` | `#f6eee5` | text ("cream") | 16.7:1 on `--bg` |
| `--muted` | `#b8a796` | secondary text | 8.2:1 on `--bg` |
| `--accent` | `#f2762e` | fox orange: selection, progress, primary buttons | 6.8:1 on `--bg` |
| `--accent-2` | `#f6a33b` | amber: gradient end, focus ring | 9.4:1 on `--bg` |
| `--on-accent` | `#1c0f06` | text and marks on filled orange | 6.6:1 on `--accent` |
| `--gradient` | `--accent` → `--accent-2` | primary buttons, avatars, tiles | |

White on fox orange reaches only about 2.8:1, so text on filled orange
is dark (`--on-accent`). Status colours (errors red, success green,
ratings yellow) are not part of the theme.

Library tiles without an image pick one of five earthy gradients
(`library_tile.rs`: ember, russet, forest, dusk, stone) and genre tiles
one of six dark earth colours (`genre_tile.rs`), by name.

## Images

The web client ships one image of its own today:
`crates/foxden-web/assets/favicon.svg` (`asset::LOGO`), a placeholder
fox mask, used as the favicon and the logo in the top bar and on the
sign-in pages. Everything else (posters, splash screens, user images)
comes from the library.

### To design

| # | Asset | Format and size | Where it goes |
|---|---|---|---|
| 1 | Logo mark (fox head or den) | SVG; legible at 16 px; full colour and one-colour versions | top bar, sign-in, favicon; the one-colour mark can join `icons.svg` |
| 2 | Wordmark "Foxden" | SVG | next to the mark |
| 3 | Lockup (mark + wordmark, horizontal) | SVG, dark and light background versions | sign-in pages, README, GitHub |
| 4 | Favicon | SVG (replaces `assets/favicon.svg`), plus 32 px and 16 px PNG | browser tab |
| 5 | Apple touch icon | 180×180 PNG, opaque | iOS home screen |
| 6 | Social card / README banner | 1280×640 PNG | GitHub social preview, README |

Optional:

| # | Asset | Format and size | Where it goes |
|---|---|---|---|
| 7 | Installable app icons | 192 and 512 PNG, plus a 512 maskable one with the mark inside the central 80% | a web app manifest (not written yet) |
| 8 | Sign-in background | about 1920×1080, dark enough under the form | sign-in pages |
| 9 | Empty-state and error illustrations | SVG | empty library, no search results, error page |
| 10 | Default splash screen | 1920×1080 | `/Branding/Splashscreen`, which answers 404 until the server has drawn one from posters (would need a small server change) |
| 11 | Denkeeper mark, wordmark and favicon | as 1–4 | the Sonarr rewrite, as a family with Foxden |

The palette above is the reference for every asset; the mark should
work on `--bg` and on white.
