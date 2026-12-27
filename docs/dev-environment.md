# Development environment

What building Foxden and running its checks need, on Linux x86-64.
Versions are those the project is built with; newer ones usually work.

## Rust

- Rust stable, at least the workspace's `rust-version` (1.100), with
  clippy, rustfmt and the `wasm32-unknown-unknown` target:
  `rustup toolchain install stable -c clippy,rustfmt -t wasm32-unknown-unknown`.
- Cargo tools:
  - `cargo install --locked sqlx-cli@0.9.0 --no-default-features --features postgres,rustls`
  - `cargo install --locked cargo-deny`
  - `cargo install --locked wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock>`
  - `cargo install --locked wasm_split_cli_support@0.2.5 --features build-binary`
    (the lazy islands' splitter, matching Leptos's `wasm_split_helpers`)
  - binaryen's `wasm-opt`, optional: a smaller web client.
- A C compiler: libwebp (`libwebp-sys`) is built from source. The
  `jxl-libjxl` build also needs a C++ compiler and cmake for the vendored
  libjxl (`jpegxl-rs`, about 2 minutes from clean).

## The GPU pipeline

The default build includes it (ADR 0041, 0042). It needs libplacebo 7.349
or newer with its headers and pkg-config file, shaderc, the Vulkan
headers and loader, and libclang (bindgen). On Arch Linux: `libplacebo`,
`shaderc`, `vulkan-headers`, `vulkan-icd-loader`, `clang`. Older
distributions' libplacebo (Ubuntu 24.04 ships 6.x) is too old: build
`foxden-server` with `--no-default-features` there, which leaves the GPU
path out.

The GPU tests need a Vulkan Video driver (Mesa's RADV or ANV, or
NVIDIA's) and skip without one. ANV needs
`ANV_DEBUG=video-decode,video-encode` in the environment (docs/pitfalls.md); `FOXDEN_REQUIRE_GPU=1` makes a missing
device fail instead, for machines that have one. Run foxden-gpu's tests
under the validation layer from time to time:
`VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation cargo test -p foxden-gpu`
(no message is expected). The HDR tone mapping reference
(`hevc_hdr10.placebo<API>.yuv`, ADR 0050) needs an ffmpeg with the
`libplacebo` filter linked to the same libplacebo (a distribution ffmpeg
usually is; `PLACEBO_FFMPEG` names another).

## PostgreSQL

The database tests need PostgreSQL 19 and a role that may create
databases: each test copies a migrated template into a database of its
own. A container is the quickest:

```sh
podman run -d --name foxden-postgres --network host \
  -e POSTGRES_USER=foxden -e POSTGRES_HOST_AUTH_METHOD=trust \
  docker.io/library/postgres:19 -c listen_addresses=127.0.0.1 -c port=5432
podman exec foxden-postgres createdb -U foxden foxden_dev
export DATABASE_URL=postgres://foxden@127.0.0.1:5432/foxden_dev
cargo sqlx migrate run --source crates/foxden-db/migrations
```

Builds without a database use the committed `.sqlx/` data; after
changing a query or a migration, `cargo sqlx prepare --workspace`
refreshes it.

The test databases' connections set `synchronous_commit = off`
(`foxden-test-database`): a commit does not wait for its WAL to reach
the disk. They are dropped after each test, and a crash loses at most
the last commits, never the cluster; parallel tests no longer queue
behind each other's flushes. Measured 2026-12-25 on a laptop (16
threads, btrfs, `cargo nextest run --workspace`, runs alternated):
287 s and 288 s with it, 365 s and 309 s without.

## jellyfin-ffmpeg

The fallback backend and many tests use jellyfin-ffmpeg 7.1.4: the
portable `linux64-gpl` tarball of release `v7.1.4-3` from
github.com/jellyfin/jellyfin-ffmpeg, unpacked anywhere. Point
`JELLYFIN_FFMPEG_DIR` at its folder; tests that need it skip without it.
The fixture scripts (`scripts/gen-*`) take that folder too.

## The web client

`cargo xtask web-build` writes the client's WASM package to
`crates/foxden-web/site/pkg/` (gitignored), which the server serves under
`/web/` (`--webdir`). `cargo xtask web-check` runs the browser checks
(AGENTS.md): it needs node 22 or newer and Chromium or Chrome (`CHROME`
names another browser), besides jellyfin-ffmpeg and `DATABASE_URL`.

## Reference sources and fixtures

- Jellyfin's sources (gitignored, for reading): `GIT_LFS_SKIP_SMUDGE=1 git
  clone --depth 1 --branch v10.11.11 https://github.com/jellyfin/jellyfin
  reference/server`, and jellyfin-web the same way into `reference/web`
  (`scripts/gen-web-strings.py` reads its translations).
- The importer's fixture (`testdata/jellyfin-10.11/`) comes from the
  official `docker.io/jellyfin/jellyfin:10.11.11` image:
  `scripts/gen-jellyfin-fixture.py` runs it without a network over a small
  library (Podman, rootless is enough).

## Builds for others

A build that others will run uses the release profile, with link-time
optimisation (`cargo build --release -p foxden-server`, several
minutes), and sets `FOXDEN_SOURCE_URL` to where its source is published,
shown on the dashboard's About page. The default JPEG XL backend,
`jxl-rust`, is AGPL-3.0: a release build with it does not compile
without `FOXDEN_SOURCE_URL` (its network clause; ADR 0008). The Arch
package sets it to the commit built, and refuses a checkout with
uncommitted or unpushed changes unless you set it yourself.

## Practical notes

- `cargo nextest run --workspace` ([cargo-nextest](https://nexte.st))
  runs the same tests as `cargo test --workspace` (there are no doc
  tests) from one pool, a process per test, where `cargo test` runs the
  test programs one after another; `.config/nextest.toml` stops a test
  after five minutes instead of letting it hold the run. Either may be
  used before a commit.
- On machines with many cores, foxden-server's integration tests can
  time out waiting for database connections (`PoolTimedOut`) under
  `cargo test`; run them with `RUST_TEST_THREADS=8`.
- `target/` grows large (hundreds of GB over months: every dependency
  version and feature combination keeps its build).
  `scripts/sweep-target` (a dry run; `--delete` removes) asks cargo which
  builds the checks' commands use and removes the others untouched for
  three days, with no cold rebuild after; `cargo clean` is the last
  resort. `CARGO_PROFILE_DEV_DEBUG=line-tables-only` keeps them smaller.
- The backup tests need 5 GB free in the temporary folder (Jellyfin's
  free-space check; below it they fail with a bare 500).
