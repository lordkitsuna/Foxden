# Foxden

Foxden is a rewrite of the [Jellyfin](https://jellyfin.org) media server
and its web client in Rust. It speaks Jellyfin 10.11's API, so the
existing Jellyfin apps (Android, Android TV, iOS, Findroid, Swiftfin,
Kodi, Infuse and the others) connect to it as they would to Jellyfin.
Behind the API it is its own design: a Linux server for a library that
an *arr manager keeps (Sonarr, Radarr and Lidarr, or Denkeeper, which
does all three), behind a reverse proxy, with PostgreSQL for its data.

[Denkeeper](https://github.com/lordkitsuna/Denkeeper), Foxden's sister
project, replaces Sonarr, Radarr and Lidarr with one program, and is the
recommended way to manage the metadata Foxden reads: it writes the NFO
files, artwork and version names Foxden expects. Sonarr, Radarr and
Lidarr work as well.

> **Status: beta (0.8).** It runs real libraries day to day and its
> features are in place; expect some rough edges still, and keep your
> Jellyfin installation until you are happy.
> Importing one leaves it untouched.

| | |
|---|---|
| ![The home page: Continue Watching, Next Up, recently added](docs/media/home.webp) | ![YouTube and Twitch subscriptions as a library](docs/media/subscriptions.webp) |
| ![A library of series](docs/media/library.webp) | ![The video player with styled subtitles](docs/media/player.webp) |
| ![An album playing in the music bar](docs/media/music.webp) | ![The Now Playing view with the queue](docs/media/now-playing.webp) |

<p>
<img src="docs/media/phone-home.webp" width="24%" alt="The home page on a phone">
<img src="docs/media/phone-subscriptions.webp" width="24%" alt="Subscriptions on a phone">
<img src="docs/media/phone-library.webp" width="24%" alt="A library on a phone">
<img src="docs/media/phone-album.webp" width="24%" alt="An album on a phone">
</p>

## What it adds

- **Transcoding on the GPU without ffmpeg.** Vulkan Video decodes H.264,
  HEVC, AV1 and VP9 and encodes H.264, HEVC and AV1; libplacebo scales,
  tone-maps HDR and burns in subtitles, all on the GPU. One code path
  serves AMD, Intel and NVIDIA. jellyfin-ffmpeg remains as the fallback
  (older codecs, machines without Vulkan Video), running in a sandbox.
- **Native media handling.** Probing, remuxing to HLS, subtitle
  extraction and conversion, and audio decoding, mixing, resampling and
  AAC encoding are done in Rust, not by starting ffmpeg.
- **Skip intro and credits, built in.** Segments come from chapter names
  and from comparing the audio of a season's episodes; no plugin needed.
- **Subtitles ready when playback starts.** Embedded text subtitles are
  extracted in the background after a scan, so clients get them from
  the first line. ASS/SSA subtitles are drawn by our own renderer, the
  same one in the browser and for burn-in.
- **A new web client.** It is rendered on the server and stays close to
  jellyfin-web's layout. It has its own video and music players (a
  queue, crossfade, gapless albums, listening together), SyncPlay,
  spoiler protection, a sleep timer that counts episodes, an audio
  only mode (the server sends the sound alone; a video left playing
  behind other apps on a phone carries on as audio), and a way to drop
  a series from Continue Watching and Next Up.
- **Sign-in through LDAP or OpenID Connect**, built in.
- **Guest links:** share a title with someone who has no account.
- **YouTube and Twitch subscriptions as a library.** Link an account on
  a [Renard](https://github.com/lordkitsuna/Renard) server (a small
  self-hosted YouTube and Twitch front end) in your settings, and the
  channels you follow become series in a Subscriptions library only you
  can see: new videos as episodes, live broadcasts while they are live,
  watched state and resume kept like any other episode, played in the
  Jellyfin apps as well. Channels join the home screen's Next Up only
  when you track them. The administrator sets the Renard address in the
  dashboard; Renard's [install guide](https://github.com/lordkitsuna/Renard/blob/main/docs/INSTALL.md)
  sets it up ([ADR 0010](docs/decisions/0010-remote-channels-via-rustpiped.md)).
- **An equalizer for your headphones.** Import the `ParametricEq.txt`
  that [AutoEQ](https://github.com/jaakkopasanen/AutoEq) makes for your
  headphones (or any EqualizerAPO parametric filter list), see its
  curve, and the music and video players play through it. Profiles are
  kept on the server for your account; each device picks its own, so
  the phone can use the earbuds' profile and the desktop the
  headphones'.

  <img src="docs/media/equalizer.webp" width="60%" alt="The equalizer settings with an AutoEQ profile">
- **Fast on large libraries.** An unchanged rescan of 120,000 items takes
  about 10 seconds; streaming a file directly costs a fraction of a CPU
  core; scans and other background work run at low priority so playback
  stays smooth. Side by side with Jellyfin 10.11 on the same library it
  starts in half the time, idles in a fifth of the memory, rescans an
  unchanged library in a second instead of 39, and answers sorted
  library pages in milliseconds instead of seconds. Numbers in
  [docs/performance.md](docs/performance.md).
- **An importer** that moves a Jellyfin 10.11 installation, or one on
  Jellyfin's unstable builds, over: users
  and their passwords, devices, watched state, favourites, playlists and
  collections ([docs/importing.md](docs/importing.md)).
- **Plugins as separate programs** in any language, using the public API
  and an event feed ([docs/plugins.md](docs/plugins.md)).

## What is different from Jellyfin

Foxden makes choices Jellyfin leaves open. Read these before moving to
it.

- **An *arr manager owns the media.** Foxden reads the NFO files and
  artwork that Denkeeper, Sonarr, Radarr or Lidarr write next to the
  media (Kodi/XBMC metadata), and the tags of music files. It has no online
  metadata providers and no "Identify": matching is the manager's job.
  Files without an NFO still show up, titled from their names.
  [docs/arr-layout.md](docs/arr-layout.md) describes the layout it reads.
- **The media are read-only.** The server keeps everything it makes
  (artwork, subtitles, trickplay images, metadata edits) in its own
  folders, and on Linux it enforces this on itself with Landlock: it
  can write only to its own folders and start only system programs and
  ffmpeg. Clients get no "Delete" for media; delete in your *arr manager
  and Foxden drops the item.
- **A reverse proxy is required for access from the internet.** Foxden
  speaks plain HTTP. nginx in front of it handles TLS, HTTP/2 and
  HTTP/3; the [guide](docs/reverse-proxy.md) has a complete
  configuration over a Unix socket.
- **PostgreSQL instead of SQLite.** Foxden needs a PostgreSQL 19 database
  of its own ([docs/postgresql.md](docs/postgresql.md)).
- **Linux first.** Foxden is built and tested on Linux. It uses Landlock
  (a sandbox for ffmpeg and the server), systemd (readiness, watchdog,
  journal) and Linux's I/O hints. Other systems are not supported as
  servers.
- **Left out on purpose:** Live TV and DVR, books and photos,
  multi-part files of one title, Jellyfin's .NET plugins, and HTTPS
  inside the server. Several versions of a title are read as Denkeeper
  names them (` - name` after the main file's name, ADR 0080).
- **Stricter where Jellyfin is lax.** Streams require a token, library
  access rules always apply, and some of Jellyfin's data bugs are fixed
  while the responses keep their shape.

The reasons behind each choice are in [docs/decisions](docs/decisions).

## Installing

### What you need

- Linux on x86-64, kernel 5.13 or newer (for Landlock; older kernels run
  without the sandbox).
- PostgreSQL 19.
- [jellyfin-ffmpeg](https://github.com/jellyfin/jellyfin-ffmpeg/releases)
  7.x, for what the native and GPU paths cannot do.
- For GPU transcoding: a Vulkan driver with Vulkan Video (Mesa's RADV
  or ANV, or NVIDIA's driver) and the Vulkan loader. Intel's ANV offers
  it only with `ANV_DEBUG=video-decode,video-encode`: turn on
  `IntelVulkanVideo` in `transcoding.toml` (ADR 0074). ANV encodes only
  on the Arc A-series and older.
- nginx, or another reverse proxy, for access from outside your network.
- Media laid out by Denkeeper, or by Sonarr, Radarr or Lidarr with Kodi
  metadata turned on.

### The release build

The latest release on the
[releases page](https://github.com/lordkitsuna/Foxden/releases) has a
tarball with the server (`foxden`) and the web client (`web/`). It is
built on a current rolling distribution (Arch Linux) and needs a glibc
and libraries as new as Arch's: libplacebo, shaderc, glslang,
SPIRV-Tools, lcms2, libdovi and the Vulkan loader. On other
distributions, build from source (below) until the portable builds
planned for the next releases.

```sh
tar xf foxden-0.8.0-beta-x86_64-linux.tar.gz
sudo install -m 755 foxden-0.8.0-beta/foxden /usr/local/bin/foxden
sudo mkdir -p /usr/local/share/foxden
sudo cp -r foxden-0.8.0-beta/web /usr/local/share/foxden/web
```

On Arch Linux, `packaging/arch` builds a package from a checkout
(`cd packaging/arch && makepkg`, then `pacman -U` the result): the server
as the `foxden` user and service, the web client, and the settings in
`/etc/foxden/environment`.

### Building from source

You need Rust 1.100 or newer with the `wasm32-unknown-unknown` target,
and the development files of libplacebo (7.349 or newer), shaderc and
the Vulkan headers.

```sh
rustup target add wasm32-unknown-unknown
export FOXDEN_SOURCE_URL="https://github.com/lordkitsuna/Foxden/tree/$(git rev-parse HEAD)"
cargo build --release -p foxden-server   # target/release/foxden
cargo xtask web-build                     # crates/foxden-web/site
```

The release build uses link-time optimization and takes several
minutes. It does not compile without `FOXDEN_SOURCE_URL`: the default
JPEG XL encoder is AGPL-3.0, so the server links to its source on the
About page ([Licence](#licence)). The line above points it at the
commit you built, which holds for an unchanged checkout; if you change
the code, publish your version and give its address instead. Building
with `--no-default-features --features jxl-libjxl,vulkan` uses libjxl
and needs no source URL.

### Setting it up

1. **Create the database**: a role and an empty database it owns. Foxden
   creates its tables itself at start
   ([docs/postgresql.md](docs/postgresql.md)).
2. **Install jellyfin-ffmpeg** where the server can find it: give its
   path with `--ffmpeg`, or put `ffmpeg` on `$PATH`.
3. **Run Foxden as a systemd service.** The
   [reverse-proxy guide](docs/reverse-proxy.md#the-servers-side) has the
   unit, with the folders, the Unix socket for nginx and the hardening.
   Keep secrets such as `DATABASE_URL` in an environment file it reads,
   and point `JELLYFIN_WEB_DIR` at the web client folder.
4. **Put nginx in front** with the same guide's configuration.
5. **Open the web client** at `/web/` and follow the setup wizard: an
   administrator account, then your libraries (one per media type, on
   the folders your *arr manager writes).

Moving from Jellyfin? Run `foxden import` against your Jellyfin
installation before the first start ([docs/importing.md](docs/importing.md)).

## Configuration

Start-up options, each also an environment variable:

| Option | Environment | Default | |
|---|---|---|---|
| `--database-url` | `DATABASE_URL` | (required) | the PostgreSQL connection |
| `--datadir` | `JELLYFIN_DATA_DIR` | `$XDG_DATA_HOME/foxden` | data: metadata, images, subtitles |
| `--configdir` | `JELLYFIN_CONFIG_DIR` | `<datadir>/config` | configuration files |
| `--cachedir` | `JELLYFIN_CACHE_DIR` | `<datadir>/cache` | caches and transcodes |
| `--logdir` | `JELLYFIN_LOG_DIR` | `<datadir>/log` | log files |
| `--webdir` | `JELLYFIN_WEB_DIR` | | the web client folder |
| `--bind` | `FOXDEN_BIND` | `0.0.0.0:8096` | the TCP address |
| `--unix-socket`, `--unix-socket-path` | | off | a socket for nginx |
| `--ffmpeg` | `JELLYFIN_FFMPEG` | `ffmpeg` on `$PATH` | jellyfin-ffmpeg |

`foxden --help` lists them all. Everything else is set in the dashboard
(`/web/`, as an administrator) and kept as TOML files in the
configuration folder (`system.toml`, `network.toml`, `encoding.toml`
and others), which can also be edited while the server is stopped.

Worth knowing:

- **Hardware transcoding** needs no setting: when the server finds a GPU
  with Vulkan Video it uses it, and its log says what it can decode and
  encode. Jellyfin's hardware acceleration choices (VAAPI, QSV, NVENC)
  are not used.
- **Behind a proxy on another host**, list that proxy in `KnownProxies`
  (network settings) so the server sees clients' real addresses
  ([docs/deployment.md](docs/deployment.md)).
- **`FOXDEN_SANDBOX=off`** turns off the Landlock sandboxes, for a
  system where they get in the way (unusual driver or font locations).
  The log says when they are off.
- **Restarting from the dashboard** under systemd starts a fresh
  process (exit status 75 with `RestartForceExitStatus=75` in the unit),
  so folders changed in the settings take effect.

More in [docs/deployment.md](docs/deployment.md).

## Licence

GPL-3.0-only ([LICENSE](LICENSE)). The default build includes
[jxl-encoder](https://crates.io/crates/jxl-encoder), the pure-Rust JPEG XL
encoder, which is AGPL-3.0: a server built with it links to its source on
the About page, so a build for others sets `FOXDEN_SOURCE_URL`
([ADR 0008](docs/decisions/0008-jpeg-xl-images.md)). Build with
`--no-default-features --features jxl-libjxl,vulkan` for libjxl instead.
Foxden is not affiliated with the
Jellyfin project; "Jellyfin" names the API it is compatible with.
