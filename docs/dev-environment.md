# Development environment

Phase 16 runs on the user's laptop (section "Laptop" below); the rest
of this file describes the cloud container used before, which can be
replaced between sessions: everything outside the repository
(toolchains, the database, ffmpeg, scratch files) may be gone. Check with
the commands under "Check", and rebuild with the steps below when
something is missing. Record version changes here.

## Check

```sh
source /home/claude/cargo-env.sh; source /home/claude/pg-env.sh
rustc --version            # 1.100.1 or newer (rust-version 1.100)
cargo sqlx --version       # 0.9.0
cargo deny --version
pg_isready -h 127.0.0.1 -p 5419 || pg_dev_start
/home/claude/tools/jellyfin-ffmpeg/ffprobe -version | head -1   # 7.1.4-Jellyfin
```

## Rebuild

- Rust: `rustup toolchain install stable --profile minimal -c clippy,rustfmt
  -t wasm32-unknown-unknown`, then `rustup default stable`. The workspace's
  `rust-version` (1.100) is the minimum; the user raises it to the latest
  stable from time to time.
  `/home/claude/cargo-env.sh` contains `source /root/.cargo/env`.
- PostgreSQL 19: the PGDG apt repository (`noble-pgdg`, key
  `ACCC4CF8.asc`), package `postgresql-19`; cluster
  `pg_createcluster 19 dev -p 5419 -- --auth=trust`, `listen_addresses =
  '127.0.0.1'`, role `jf LOGIN CREATEDB`, database `foxden_dev` owned by `jf`
  (PostgreSQL 15+ gives no create rights on `postgres`'s public schema).
  `/home/claude/pg-env.sh` exports `DATABASE_URL=postgres://jf@127.0.0.1:5419/foxden_dev` and
  defines
  `pg_dev_start` (`pg_ctlcluster 19 dev start`). (Until 2026-12 the cluster
  was built from source without ICU; the PGDG build has ICU.)
- A C compiler (`cc`, the image's gcc) builds libwebp for `libwebp-sys`
  (foxden-images' WebP output).
- cmake and a C++ compiler build the vendored libjxl (`jpegxl-rs`, the
  server's default `jxl-libjxl` feature; about 2 minutes from clean).
- The GPU pipeline (Phase 16) needs, to build: libplacebo 7.349 or newer
  with its headers and pkg-config file, and libclang (bindgen, ADR 0042);
  to run its tests: a Vulkan Video driver and the Vulkan loader.
  The HDR tone mapping reference (`hevc_hdr10.placebo<API>.yuv`, ADR 0050)
  needs an ffmpeg with the `libplacebo` filter linked to the same
  libplacebo (a distribution ffmpeg usually is; `PLACEBO_FFMPEG` names
  another).
  Ubuntu 24.04's libplacebo (6.x) is too old for the workspace build;
  without a newer one, build foxden-server with `--no-default-features`.
- `target/` grows past 50 GB with tests and the JPEG XL variants; when the
  disk runs low, `cargo clean` (a full rebuild then takes about 10
  minutes).
- Apply the migrations before building (the `query!` macros check
  against the live database): `cargo sqlx migrate run --source
  crates/foxden-db/migrations`.
- `cargo install --locked sqlx-cli@0.9.0 --no-default-features
  --features postgres,rustls` and `cargo install --locked cargo-deny`.
- jellyfin-ffmpeg 7.1.4 (fixture oracle): the portable linux64-gpl tarball
  of release `v7.1.4-3` from github.com/jellyfin/jellyfin-ffmpeg, unpacked
  into `/home/claude/tools/jellyfin-ffmpeg`. `scripts/gen-probe-fixtures.sh
  /home/claude/tools/jellyfin-ffmpeg` regenerates the probe fixtures.
- Jellyfin 10.11.11 (importer fixture, Phase 18): the official image
  `docker.io/jellyfin/jellyfin:10.11.11` in Podman (rootless is enough).
  `scripts/gen-jellyfin-fixture.py` runs it without a network over a
  small library and rewrites `testdata/jellyfin-10.11/` (user ids, dates
  and image names change on every run).
- ffmpeg 7.1 sources for reading (not building): fetch single files from
  `raw.githubusercontent.com/FFmpeg/FFmpeg/n7.1/<path>` into
  `.agent-tmp/ffsrc/`.
- The web client's WASM package (ADR 0032): the `wasm32-unknown-unknown`
  target and wasm-bindgen-cli at Cargo.lock's `wasm-bindgen` version
  (`cargo install wasm-bindgen-cli --version 0.2.130 --locked`); binaryen's
  `wasm-opt` is optional (smaller module). `cargo xtask web-build` writes
  `crates/foxden-web/site/pkg/` (gitignored), which foxden-server serves under
  `/web/pkg/` (`--webdir`, `JELLYFIN_WEB_DIR`). Trunk is no longer used.
  The lazy islands need `wasm-split-cli` from the crate matching Leptos's
  `wasm_split_helpers` (0.2.x), the one cargo-leptos 0.3.13 links:
  `cargo install --locked wasm_split_cli_support@0.2.5 --features
  build-binary` (installed 2026-12-08, approved by the user).
- Browser checks of the web client: Chrome for Testing is at
  `/usr/bin/google-chrome`; `npm install puppeteer-core` in a scratch
  folder drives it (headless, `--no-sandbox`).
- `reference/` (the C# sources, gitignored): the server can be cloned
  from the public repository at the target tag:
  `GIT_LFS_SKIP_SMUDGE=1 git clone --depth 1 --branch v10.11.11
  https://github.com/jellyfin/jellyfin reference/server` (run
  `find reference -maxdepth 1 -name '*:*'` first; it must print nothing).
  `reference/web` (jellyfin-web 10.11.x) the same way when a step needs it.

## Laptop (Phase 16: Arch Linux, AMD APU)

Phase 16 (GPU pipeline) runs in a terminal session on the user's laptop
instead of the cloud container (from 2026-12-09). The machine is set
up by the user; the agent checks it and does not reinstall system
packages. State as checked on 2026-12-08:

- CachyOS (Arch based), kernel 7.2 (`cachyos-hardened`), 16 threads,
  14 GB RAM, ample disk. The RAM is the limit: watch for the linker
  being killed on full builds, and lower `CARGO_BUILD_JOBS` if it is.
- Rust 1.100.1 (rustup, `wasm32-unknown-unknown` installed), sqlx-cli
  0.9.0, cargo-deny 0.22.3, wasm-bindgen-cli 0.2.130 and
  wasm-split-cli in `~/.cargo/bin`. No `wasm-opt`.
- PostgreSQL 19.0 in Podman: container `jf-postgres` (image
  `docker.io/library/postgres:19`), host networking, started with
  `-c listen_addresses=127.0.0.1 -c port=5419`, data in the volume
  `jf-pgdata`, trust authentication, `POSTGRES_USER=jf` (a superuser,
  so it may create databases). It is not restarted automatically:
  `podman start jf-postgres` after a reboot. The host has no `psql` or
  `pg_isready`; use `podman exec jf-postgres psql -h 127.0.0.1 -p 5419
  -U jf -d foxden_dev`. The development database is `foxden_dev`
  (the `jf` databases from before the rename are gone); `DATABASE_URL`
  is not set in the shell: export
  `postgres://jf@127.0.0.1:5419/foxden_dev` for the checks and
  `cargo sqlx`.
- jellyfin-ffmpeg 7.1.4 at `$JELLYFIN_FFMPEG_DIR`.
- `reference/server` and `reference/web` are present.
- Chromium (`/usr/bin/chromium`) for browser checks, not
  `google-chrome`.

### GPU

AMD Radeon 780M (RDNA3, Phoenix, VCN 4), driver RADV from Mesa 26.3.1,
Vulkan 1.4.363. Packages: `mesa`, `vulkan-radeon`, `vulkan-headers`,
`vulkan-validation-layers` (`VK_LAYER_KHRONOS_validation`),
`vulkan-icd-loader`, `libplacebo` 7.387, `shaderc` (`glslc`),
`clang` and `rust-bindgen` (on `PATH` as `bindgen`). `/dev/dri/renderD128`
is world-accessible. The GPU also runs the user's main model: tests use
tiny clips only.

RADV offers these video extensions: `VK_KHR_video_queue`,
`VK_KHR_video_decode_queue`, `VK_KHR_video_decode_h264`, `_h265`,
`_av1`, `_vp9`, `VK_KHR_video_encode_queue`, `VK_KHR_video_encode_h264`,
`_h265`, `_av1`, `VK_KHR_video_encode_feedback2`,
`VK_KHR_video_encode_intra_refresh`,
`VK_KHR_video_encode_quantization_map`, `VK_KHR_video_maintenance1` and
`2`. Decode (H.264, HEVC, AV1, VP9) is on its own queue family without
query result status support; encode (H.264, HEVC, AV1) on another, with
it. List them again with `vulkaninfo | grep -oE 'VK_KHR_video[a-z0-9_]*'
| sort -u`.

- foxden-server's integration tests time out on 16 threads now and then
  (`failed to connect test pool: PoolTimedOut`: every test makes its own
  database, and sqlx waits 30 s for one of its 20 shared connections).
  Run that target with `RUST_TEST_THREADS=8` (faster, too): `cargo test
  --workspace --exclude foxden-server`, then `RUST_TEST_THREADS=8 cargo test
  -p foxden-server`.
  Without foxden-server in the build, foxden-web compiles without its `ssr`
  feature, so a crate's tests must not lean on a dependency another
  member's features switch on (foxden-web's tests got `serde_json` as a
  dev-dependency for this).
- The laptop has no git identity. Commit as the project always has,
  without changing the git configuration: `git -c user.name=Claude -c
  user.email=noreply@anthropic.com commit ...`.
- foxden-gpu's device tests skip without a Vulkan Video device. Here run
  them with `FOXDEN_REQUIRE_GPU=1`, so a missing device fails instead of
  skipping, and from time to time under the validation layer:
  `VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation cargo test -p foxden-gpu`
  (its messages go to stdout; none is expected).

Check:

```sh
rustc --version; cargo sqlx --version; cargo deny --version
podman start jf-postgres   # if not running
podman exec jf-postgres psql -h 127.0.0.1 -p 5419 -U jf -d jf -Atc 'select version()'
"$JELLYFIN_FFMPEG_DIR/ffprobe" -version | head -1   # 7.1.4-Jellyfin
vulkaninfo --summary | grep -E 'deviceName|driverInfo'
```

## Limits

- Disk is a fixed allowance; `target/` grows to ~30 GB. On "No space left
  on device" delete `target/debug/incremental` (also after test runs).
- crates.io's web API refuses requests without a User-Agent;
  `scripts/crate-info` sends one.

## Disk space

`target/debug` grows past 50 GB over many builds (every test binary per
change), and only about 70 GB are usable: a full check can then fail at
linking ("No space left on device", or the linker dying with a bus
error). Run the checks with `CARGO_PROFILE_DEV_DEBUG=line-tables-only`
in the environment (much smaller test binaries; the repository's profile
is unchanged), `rm -rf target/debug/incremental` after test runs, and
`cargo clean` when less than 10 GB are free (a full rebuild then takes
about ten minutes). Below 5 GB free the backup tests fail too
(`NotEnoughSpace`, Jellyfin's free-space check, reported as a bare 500).
Cargo keeps old builds as hash-named folders under `target/debug/build/
<crate>/`: removing those untouched for a day (`find target/debug/build
-mindepth 2 -maxdepth 2 -type d -mmin +600 -exec rm -rf {} +`) freed
17 GB without a rebuild of what is current.

