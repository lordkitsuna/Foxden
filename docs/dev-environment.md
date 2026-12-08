# Development environment

The agent works in a cloud container that can be replaced between sessions:
everything outside the repository (toolchains, the database, ffmpeg, scratch
files) may be gone. Check with the commands under "Check", and rebuild with
the steps below when something is missing. Record version changes here.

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
  '127.0.0.1'`, role `jf LOGIN CREATEDB`, database `jf` owned by `jf`
  (PostgreSQL 15+ gives no create rights on `postgres`'s public schema).
  `/home/claude/pg-env.sh` exports `DATABASE_URL=postgres://jf@127.0.0.1:5419/jf` and
  defines
  `pg_dev_start` (`pg_ctlcluster 19 dev start`). (Until 2026-12 the cluster
  was built from source without ICU; the PGDG build has ICU.)
- A C compiler (`cc`, the image's gcc) builds libwebp for `libwebp-sys`
  (jf-images' WebP output).
- cmake and a C++ compiler build the vendored libjxl (`jpegxl-rs`, the
  server's default `jxl-libjxl` feature; about 2 minutes from clean).
- `target/` grows past 50 GB with tests and the JPEG XL variants; when the
  disk runs low, `cargo clean` (a full rebuild then takes about 10
  minutes).
- Apply the migrations before building (the `query!` macros check
  against the live database): `cargo sqlx migrate run --source
  crates/jf-db/migrations`.
- `cargo install --locked sqlx-cli@0.9.0 --no-default-features
  --features postgres,rustls` and `cargo install --locked cargo-deny`.
- jellyfin-ffmpeg 7.1.4 (fixture oracle): the portable linux64-gpl tarball
  of release `v7.1.4-3` from github.com/jellyfin/jellyfin-ffmpeg, unpacked
  into `/home/claude/tools/jellyfin-ffmpeg`. `scripts/gen-probe-fixtures.sh
  /home/claude/tools/jellyfin-ffmpeg` regenerates the probe fixtures.
- ffmpeg 7.1 sources for reading (not building): fetch single files from
  `raw.githubusercontent.com/FFmpeg/FFmpeg/n7.1/<path>` into
  `.agent-tmp/ffsrc/`.
- The web client's WASM package (ADR 0032): the `wasm32-unknown-unknown`
  target and wasm-bindgen-cli at Cargo.lock's `wasm-bindgen` version
  (`cargo install wasm-bindgen-cli --version 0.2.130 --locked`); binaryen's
  `wasm-opt` is optional (smaller module). `cargo xtask web-build` writes
  `crates/jf-web/site/pkg/` (gitignored), which jf-server serves under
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

