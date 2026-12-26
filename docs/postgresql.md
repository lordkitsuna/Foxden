# PostgreSQL: setup, backups and upgrades

Foxden keeps its library, users and settings in PostgreSQL 19. It
creates its own tables at startup (and on each update), so it needs only
an empty database that it owns. This guide covers running PostgreSQL on
the same host, from packages or in a container, backing it up, and
upgrading it.

Tested (December 2026) with the official `postgres:19` image (19.0) in
Podman:
- the container setup below;
- the server connecting over the shared socket as an ordinary (not
  superuser) role;
- a backup taken while the server ran and restored into a new database
  (library, played state and sign-ins intact);
- PostgreSQL restarting under a running server;
- the container upgrade procedure's steps, with 19 standing in for the
  next version.

Not tested here:
- peer authentication on a host install;
- the tuning values (starting points, not measurements);
- a real major-version upgrade (none exists yet for 19).

## What the server needs

- PostgreSQL 19 (released 2026-11-19, supported until November 2031).
- The `pg_trgm` extension, which the server creates itself (it is a
  trusted extension: the database's owner may create it). It ships with
  PostgreSQL; the PGDG RPMs put it in `postgresql19-contrib`.
- A role that owns the database. It needs no other rights: not
  superuser, not `CREATEDB`.
- At most 16 connections (`--database-max-connections`), plus 4 while
  importing from Jellyfin. PostgreSQL's default of 100 leaves room.

`DATABASE_URL`, in the server's environment file (`chmod 600`), says
where the database is. Over a Unix socket, give the socket's folder as
`host`:

```
DATABASE_URL=postgres:///jellyfin?host=/run/postgresql&user=jellyfin
```

Over TCP, `postgres://jellyfin:PASSWORD@127.0.0.1:5432/jellyfin`. Use a
password of letters and digits (`openssl rand -hex 24`): other
characters must be percent-encoded in a URL, and `+`, `&`, `#` or `=`
break the `?password=` form below.

The server sets two time limits on the connections that serve
requests, in the connection's startup options: a statement may run 30
seconds (`statement_timeout`) and a transaction may sit idle 60 seconds
(`idle_in_transaction_session_timeout`). A request that is cancelled
does not stop its query on the server; the limit does, and frees the
connection. Migrations and library scans (on a pool of their own) run
without limits, and backups, restores and the Jellyfin import lift them
for their transaction. A role or database
setting of these (`ALTER ROLE ... SET statement_timeout`) is overridden
for requests and applies to the rest.

The server's `/health` answers `Unhealthy` (503) while the database
cannot be reached, as Jellyfin's does, and the server reconnects by
itself when it comes back. If PostgreSQL is not up when the server
starts, the server exits: `Restart=on-failure` with `RestartSec=5s` in
its unit retries until it is.

## On the same host, from packages

Distributions often carry an older major version (Arch and Fedora were
at 18 in December 2026). The PostgreSQL project's own repositories have
19 for Debian, Ubuntu, Fedora and RHEL: https://www.postgresql.org/download/.
Elsewhere, use the container below.

Debian's and Ubuntu's packages create and start a cluster. With the
PGDG RPMs, create it first:

```sh
/usr/pgsql-19/bin/postgresql-19-setup initdb
systemctl enable --now postgresql-19
```

(The service is then `postgresql-19.service`: put that name in the
server unit's `After=`.)

Create the role and the database:

```sh
sudo -u postgres createuser jellyfin
sudo -u postgres createdb --owner=jellyfin jellyfin
```

With the server running as the system user `jellyfin`, peer
authentication over the socket needs no password: PostgreSQL asks the
kernel which user is connecting. Debian's and Ubuntu's `pg_hba.conf`
already allow it (`local all all peer`). Elsewhere, add this line above
the other `local` lines, check that no `local` line says `trust`, and
reload PostgreSQL (`systemctl reload`):

```
# TYPE  DATABASE  USER      METHOD
local   jellyfin  jellyfin  peer
```

```
DATABASE_URL=postgres:///jellyfin?host=/run/postgresql&user=jellyfin
```

`/run/postgresql` is the socket folder on Debian and Ubuntu (where
`/var/run/postgresql` is the same folder). Give it explicitly, so the
server does not depend on its search order (`PGHOST`, then
`/var/run/postgresql`, `/tmp`, then TCP).

## In a container

The official image (`postgres:19`, Docker or Podman). Two things differ
from older guides:

- Since 18 the volume is `/var/lib/postgresql`, not
  `/var/lib/postgresql/data`; the data lives in `19/docker` below it.
  An old-style mount makes the container refuse to start.
- The image trusts every connection over its Unix socket, without a
  password. That is harmless inside the container, but this setup
  shares the socket with the host, where any local user could then
  connect as any role. `POSTGRES_INITDB_ARGS` below makes the socket ask
  for a password too. It acts only when the database is first created:
  for an existing one, change `trust` to `scram-sha-256` in the volume's
  `pg_hba.conf` and reload (`docker compose kill -s HUP postgres`).

```yaml
# compose.yaml (docker compose, podman compose)
services:
  postgres:
    image: docker.io/library/postgres:19
    restart: unless-stopped
    environment:
      POSTGRES_PASSWORD_FILE: /run/secrets/postgres-password
      POSTGRES_INITDB_ARGS: --auth-local=scram-sha-256 --auth-host=scram-sha-256
    secrets:
      - postgres-password
    volumes:
      - postgres-data:/var/lib/postgresql
      # The socket, shared with the server on the host.
      - /run/jellyfin-postgres:/var/run/postgresql
    # Docker's default /dev/shm (64 MB) can be too small for parallel
    # queries.
    shm_size: 256m
    # A clean shutdown can take a while; a killed one means recovery at
    # the next start.
    stop_grace_period: 2m
    # Over TCP: the socket answers already while the image is still
    # setting up the database on first start.
    healthcheck:
      test: ["CMD", "pg_isready", "-h", "127.0.0.1", "-U", "postgres"]
      interval: 10s
      timeout: 5s
      retries: 5
secrets:
  postgres-password:
    file: ./postgres-password.txt   # the superuser's; chmod 600
volumes:
  postgres-data:
```

The socket folder must exist before the container starts, and `/run`
is emptied at boot. Have systemd create it:

```
# /etc/tmpfiles.d/jellyfin-postgres.conf
d /run/jellyfin-postgres 0755 root root -
```

(`systemd-tmpfiles --create` makes it now.) At each start the container
makes the folder its own: owned by the image's `postgres` user, UID
999, as the host sees it with Docker. Check what that UID is on the
host (`getent passwd 999`): that account could put a socket of its own
there while PostgreSQL is down, and receive the server's password. It
must be unused or trusted.

Then create the server's role and database, with a password of its own.
Commands in the container need the superuser's password, since the
socket asks for one:

```sh
openssl rand -hex 24      # the server's password
docker compose exec postgres psql -X -U postgres \
    -c "CREATE ROLE jellyfin LOGIN PASSWORD 'the-password'" \
    -c "CREATE DATABASE jellyfin OWNER jellyfin"
```

```
DATABASE_URL=postgres:///jellyfin?host=/run/jellyfin-postgres&user=jellyfin&password=the-password
```

The setup was tested with the same options given to `podman run`.
Rootless Podman cannot write to `/run`: there, the socket folder goes
somewhere its user owns (`$XDG_RUNTIME_DIR/jellyfin-postgres`), and the
server has to run as that same user to reach it.

When the server runs in a container too, put both in one compose file
and give the server the same socket volume, or connect over the
compose network (`postgres://jellyfin:PASSWORD@postgres:5432/jellyfin`).
Do not publish port 5432 to the network.

## Tuning

PostgreSQL's defaults are sized for a small machine; a library database
is a few hundred MB at most, and most of it can stay in memory.
Starting points for a home server that also runs the media server (not
measured with this server):

```
shared_buffers = 1GB            # default 128MB; ~25 % of RAM on a
                                # machine for PostgreSQL alone
effective_cache_size = 8GB      # default 4GB; about half of RAM
random_page_cost = 1.1          # data on an SSD (default 4.0, for disks;
                                # a common choice, not an official one)
```

On a host install, put them in `postgresql.conf` or set them with
`ALTER SYSTEM`. In a container, give them on the command line, which
survives a move to a new volume (`ALTER SYSTEM` does not):

```yaml
    command: [postgres, -c, shared_buffers=1GB, -c, effective_cache_size=8GB,
              -c, random_page_cost=1.1]
```

Leave the rest: 19's defaults already turn off JIT and use asynchronous
I/O (`io_method = worker`), and clusters created by 18 or 19 have data
checksums on. Changing `shared_buffers` needs a restart.

## Backups

There are two kinds, and a full backup has both the database and the
server's folders.

**The server's own backups** (Dashboard → Backups, Jellyfin's `/Backup`
API): one zip in `<data>/backups/` with the database, the configuration
folder and the data folder, taken while the server runs. They restore
onto the same server version only (the same database schema), from the
dashboard. They are the simple choice for "go back to last night".

**pg_dump**, for the database on its own: it restores onto any later
server and PostgreSQL version, and is how a move to another machine or
a major-version upgrade carries the data. It is consistent while the
server runs.

```sh
# Host install:
sudo -u postgres pg_dump --format=custom --dbname=jellyfin \
    --file=/var/backups/jellyfin/jellyfin.dump
# Container (the socket asks for the superuser's password):
docker compose exec -T postgres sh -c \
    'PGPASSWORD="$(cat /run/secrets/postgres-password)" exec pg_dump -U postgres --format=custom jellyfin' \
    > /var/backups/jellyfin/jellyfin.dump
```

Back up the server's folders alongside (at the same time, or with the
server stopped for an exact match): the configuration folder (settings,
`network.toml`), the data folder (images, metadata, the server's own
backups), and the media. The cache folder can be rebuilt.

On a host install, run the dump nightly with a systemd timer. It writes
a new file and replaces the old one only when the dump succeeded:

```ini
# /etc/systemd/system/jellyfin-db-backup.service
[Service]
Type=oneshot
User=postgres
# /usr/pgsql-19/bin/pg_dump with the PGDG RPMs.
ExecStart=/usr/bin/pg_dump --format=custom --dbname=jellyfin \
    --file=/var/backups/jellyfin/jellyfin.dump.new
ExecStartPost=/usr/bin/mv /var/backups/jellyfin/jellyfin.dump.new \
    /var/backups/jellyfin/jellyfin.dump

# /etc/systemd/system/jellyfin-db-backup.timer
[Timer]
OnCalendar=daily
Persistent=true
[Install]
WantedBy=timers.target
```

`/var/backups/jellyfin` must be writable by `postgres`. Turn it on with
`systemctl enable --now jellyfin-db-backup.timer`. Copy the dumps off
the machine; a backup on the same disk does not survive the disk.

### Restoring a dump

Stop the server. A dump holds no roles: on a new machine, create the
`jellyfin` role first (as above). Then restore into a new, empty
database owned by it, and point `DATABASE_URL` at it (or drop the old
one and reuse its name):

```sh
sudo -u postgres createdb --owner=jellyfin jellyfin_restored
sudo -u postgres pg_restore --dbname=jellyfin_restored --role=jellyfin \
    --no-owner --jobs=4 --exit-on-error /var/backups/jellyfin/jellyfin.dump
```

`--no-owner` with `--role` makes the server's role own what is restored.
`--jobs` restores tables in parallel and needs the dump as a file (not
on standard input): in a container, copy it in first (`docker compose
cp`) and run the same commands there with `PGPASSWORD` as above. A dump
from an older server version is brought up to date by the server's
migrations when it starts.

## Upgrades

**Minor versions** (19.0 → 19.1, every few months): bug and security
fixes, the same data format. Update the package, or pull the image and
recreate the container. The server reconnects by itself.

**Major versions** (19 → 20, yearly; 20 is planned for September 2027)
change the data format: the new version cannot start on the old data.
Stop Foxden first in every case, and use the new version's tools:
a dump made by an older `pg_dump` may not load into a newer server.

- Debian and Ubuntu: installing `postgresql-20` creates an empty
  `20/main` cluster, which `pg_upgradecluster` will not overwrite.

  ```sh
  pg_dropcluster 20 main --stop
  pg_upgradecluster 19 main     # dump and restore; --method=link is
                                # faster on large databases
  # Check the server against the new cluster (now on port 5432), then:
  pg_dropcluster 19 main
  ```

- Other host installs: `pg_upgrade` (see its documentation), or a dump
  and restore.
- Containers: a dump and restore. A library database is small, so this
  takes minutes. Dump with the new image's `pg_dumpall`, reaching the
  old server through the shared socket:

  ```sh
  docker run --rm -v /run/jellyfin-postgres:/run/postgresql \
      -e PGPASSWORD="$(cat postgres-password.txt)" postgres:20 \
      pg_dumpall -h /run/postgresql -U postgres > all.sql
  docker compose down
  # In compose.yaml: image postgres:20, and a new volume (keep the old
  # one until the new one is checked). Keep the same password file and
  # POSTGRES_INITDB_ARGS: the socket's settings are not in the dump.
  docker compose up -d --wait
  docker compose exec -T postgres sh -c \
      'PGPASSWORD="$(cat /run/secrets/postgres-password)" exec psql -X -U postgres' \
      < all.sql
  ```

  The restore reports `ERROR: role "postgres" already exists`; that is
  expected, and it goes on. `pg_dumpall` carries the roles and their
  passwords along, the superuser's included: with a different password
  file, the restore stops partway, once the superuser's password has
  changed under it. Images that run `pg_upgrade` in place exist
  (`tianon/postgres-upgrade`, `pgautoupgrade`); they are third-party,
  not the official image.
