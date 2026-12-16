# 0032. Web client layout: one crate, two features, pages over the API router

## Context

ADR 0007 chose server-rendered pages with Leptos islands and asked a
prototype (P15.3) to settle the crate layout. It also said server
rendering would read data "through the same service functions as the API
(no HTTP loopback)". Those reads (visibility, user data, DTO fields)
live inside foxden-api's handlers, behind its extractors; calling them from
foxden-web would need a second, parallel API surface and would put foxden-web
above foxden-api in the layer table.

## Decision

- `foxden-web` is one library crate with two features. `ssr` (enabled by
  foxden-server) holds the pages and an axum router; `hydrate` holds the WASM
  entry (`hydrate()`, then Leptos's island loader). The WASM is built by
  `cargo xtask web-build`: `cargo rustc --crate-type cdylib` for
  `wasm32-unknown-unknown` (release), `wasm-bindgen --target web`, and
  `wasm-opt -Oz` when it is installed. No trunk, no cargo-leptos; host
  builds never produce a cdylib.
- Pages are axum handlers that fetch their data first, then render a
  Leptos view to HTML with Leptos's island hydration script. The islands
  router (client navigation that keeps the player alive) comes with the
  app shell in P15.4.
- Pages read data by calling the API router in process (a tower
  `oneshot`, the browser's token in the `Authorization` header and the
  browser request's extensions, so the client origin is the browser's)
  and decode `foxden-model` DTOs. Authentication, visibility and DTO shape are
  exactly what every client gets, there is one code path to test, and
  `foxden-web` keeps depending on `foxden-model` only (layer table unchanged).
  The cost is a JSON encode and decode per call (measured below: well
  under a millisecond). This
  replaces ADR 0007's "service functions" line.
- Sign-in is a plain form posted to the web router, which authenticates
  in process (`/Users/AuthenticateByName`) and keeps the token in an
  `HttpOnly`, `SameSite=Lax` cookie (also `Secure` when the request
  came over HTTPS, as a trusted proxy says); pages read it from there. An island
  that calls the API gets the token as a prop.
- The client lives under `/web/` in jellyfin-web's place (user decision
  2026-12-07; it started under `/foxden/web/` for the prototype). `--webdir`
  names its site folder. The server's `BaseUrl` reaches the pages as a
  request extension (`foxden_web::BasePath`): pages link relative to
  `<base href="{BaseUrl}/">`, redirects and the cookie path spell it out.
  jellyfin-web's start page (`/web/index.html`) and its hash routes from
  old bookmarks (`#/details?id=`, `#!/...?parentId=`) lead to our pages.
  Desktop apps that load the server's web client show ours; their native
  players hook into jellyfin-web, so until P15.9 talks to them they play
  in their browser engine.

- Static files (theme, icon sprite, logo) are built into the server and
  served under `/web/assets/` with their content's FNV-1a hash in the
  name, cached for a year. The theme is inlined until the browser has
  it: once the page is loaded, navigation.js fetches it and sets a
  `foxden_theme` cookie with the version (its response sets one too), and
  later pages link it. A `<link rel="prefetch">` did this first; it kept
  some Firefox pages loading forever, and when the service worker
  answered it from its cache no cookie came, so every page stayed
  inlined. Linking it from the start
  doubled the first paint on a slow link (464 ms against 216 ms); inlined
  it costs about 11 KB of HTML (3 KB compressed) on the first pages only.
- The app shell needs no script: the library drawer and the user menu
  are HTML popovers (`popover`, `popovertarget`); on wide screens the
  drawer is a sidebar by CSS alone.

- Strings are jellyfin-web's own translations (GPL-2.0-or-later, usable
  under our GPL-3.0), only the keys the client uses, copied by
  `scripts/gen-web-strings.py` and built in. The language is the one the
  browser chose in our settings (`foxden_language` cookie; jellyfin-web also
  keeps it per device), else the best of `Accept-Language`, matched as
  jellyfin-web matches (exact, then the base language), else US English;
  right-to-left languages get `dir="rtl"`.

- Islands call the API with `BrowserApi` (P15.5): the browser's `fetch`
  through web-sys and wasm-bindgen-futures (gloo-net would add a layer
  for nothing we need; the client cost about 2 KB of WASM), the page's
  `Authorization` header passed as a prop, paths relative to
  `<base href>`. They send small structs of their own with Jellyfin's
  field names rather than `foxden-model`'s DTOs: the three playback DTOs
  alone took the package from 158 KB to 217 KB (their serializers pull
  in `BaseItemDto`'s). `foxden-model` stays on the server side.
- Sign-in returns to the page that asked for it (`?next=`, accepted only
  below `/web/`). Quick Connect needs no script either: its page asks
  for a code, keeps the secret in an `HttpOnly` cookie and reloads every
  5 s (`Refresh`) until the code is approved, then signs in.

- Card images use one address per size with a `srcset` of widths; the
  server picks JPEG XL, WebP or JPEG from `Accept` (ADR 0008) and says
  `Vary: Accept`, so `<picture>` sources would only repeat that. Until an
  image loads, its card shows the blurhash's average colour (four
  characters of the hash, decoded on the server): a whole decoded
  blurhash would cost a script or an image per card.

## Consequences

foxden-server depends on `foxden-web` with `ssr` and nests its router; the WASM
package is a build artefact served from the site folder (`--webdir`). Page handlers cannot reach anything the public API
does not offer, which keeps the web client honest but means a page
needing a new read gets a new (possibly `/foxden/`) endpoint first.

## Measurements (P15.3b, 2026-12-07)

Release server on loopback; headless Chrome 158 with Lighthouse's mobile
preset (150 ms round trip, 1.6 Mbit/s down, 750 kbit/s up, CPU four times
slower), cold cache, no HTTP compression yet (P15.6):

| Page | HTML | Everything | First paint | Islands live |
|---|---|---|---|---|
| Sign-in | 2.2 KB | 2.7 KB | 224 ms | (none) |
| Libraries | 3.0 KB | 3.5 KB | 216 ms | (none) |
| Library, 6 posters | 6.4 KB | 212 KB | 236 ms | 784 ms |
| Library, 300 posters | 109 KB (18 KB gzip) | 330 KB | 208 ms | 1427 ms |
| Movie with player | 5.2 KB | 214 KB | 252 ms | 864 ms |

(Measured again under `/web/` in P15.4a, with the icon. P15.3b's first
run built the package with the plain release profile by mistake: 254 KB
of WASM, the same first paint.)

First paint is one round trip after the HTML arrives on every page: no
script stands in its way. The WASM package (both islands, Leptos's
runtime, serde_json for props) is 158 KB with the `wasm-release`
profile and `wasm-opt -Oz` (69 KB gzip), plus 34 KB of JS (7 KB gzip),
loaded once and cached; pages without islands load none of it. Images
are lazy (only visible posters load).

With compression and page ETags (P15.6c), the same link, release build:
the 300-poster page's HTML goes from 109 KB to 24 KB, the WASM from
158 KB to 75 KB, and its islands are live after 534 ms instead of
1.4 s; first paint stays 0.27 to 0.33 s.

In-process API cost: the 300-poster page takes 13.5 ms (median) against
9.7 ms for its `/Items` call and 3.4 ms for `/Items/{id}` made directly:
decoding the JSON and rendering add well under a millisecond.
