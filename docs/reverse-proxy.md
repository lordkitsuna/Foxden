# Reverse proxy: nginx over the Unix socket (ADR 0006)

Foxden speaks plain HTTP only. On the internet it sits behind a
reverse proxy that does TLS, HTTP/2 and HTTP/3. The recommended setup is
nginx on the same host, talking to the server over its Unix socket:

```
clients ──TLS: HTTP/1.1, HTTP/2, HTTP/3 (QUIC)──▶ nginx ──HTTP/1.1, Unix socket──▶ Foxden
```

The socket skips the TCP stack between the two, needs no port, and is
trusted for forwarded headers without configuration (the server takes
the client's address from `X-Forwarded-For` on it).

Tested (December 2026) with nginx 1.31.11 built against OpenSSL 4.1.1
(native QUIC API) and ngx_brotli as a dynamic module, and curl 8.23
(ngtcp2) as the client, using the configuration below as written (paths
and ports aside):

- HTTP/1.1, HTTP/2 and HTTP/3 to the API and the web client;
- byte ranges (206) on direct streams, HLS playlists and segments
  during a transcode, uploads of 4.5 MB;
- the WebSocket, with the headers the server receives on it;
- the client's address as the server sees it (a forged
  `X-Forwarded-For` is replaced), and the server's public address;
- Brotli for files nginx serves itself, and the server's own
  compression passed through;
- the server under the systemd hardening below (as a user service):
  start, scan, direct stream, a GPU transcode;
- nginx over TCP, on the same host over loopback (keepalive, forwarded
  headers, the WebSocket).

A 285 MB direct stream ran through nginx at the same speed as straight
from the socket on all three protocols: no measurable throughput loss
for one client. CPU use was not measured.

## Versions

- nginx 1.29.7 or newer (current: mainline 1.31.11, stable 1.30.9, both
  security releases). 2026 brought many HTTP/2 and HTTP/3 security
  fixes: run a current release. Older releases work too, with the two
  lines marked "before 1.29.7" in the site configuration. Check
  `nginx -V` for `--with-http_v3_module` and `--with-http_v2_module`.
- OpenSSL 3.5.1 or newer. nginx 1.29.1+ then uses OpenSSL's own QUIC
  API instead of its compatibility layer, and the post-quantum key
  exchange `X25519MLKEM768` is available. With an older OpenSSL
  (Debian 12, Ubuntu 24.04), HTTP/3 still works through the
  compatibility layer, but remove `X25519MLKEM768:` from
  `ssl_ecdh_curve`: nginx refuses to start with a group OpenSSL does
  not know.
- ngx_brotli, for Brotli on what nginx compresses itself (see
  "nginx.conf"). Distribution packages exist (Debian and Ubuntu:
  `libnginx-mod-http-brotli-filter` and `-static`; Arch:
  `nginx-mod-brotli`); they load themselves, so leave out the
  `load_module` lines below. Otherwise build it as a dynamic module
  against the same nginx version (the module builds its bundled
  Brotli library itself):

  ```sh
  git clone --recurse-submodules https://github.com/google/ngx_brotli
  # nginx's source, the same version as the installed binary:
  cd nginx-1.31.11
  ./configure --with-compat <the arguments `nginx -V` prints> \
      --add-dynamic-module=../ngx_brotli
  make modules
  cp objs/ngx_http_brotli_*_module.so /usr/lib/nginx/modules/
  ```

## The server's side

Run Foxden with the socket in its own runtime directory, reachable
by a group nginx joins. A systemd unit (paths are examples):

```ini
# /etc/systemd/system/foxden.service
[Unit]
Description=Foxden
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
# The server tells systemd when it takes requests, and keeps a watchdog
# fed: if it stops answering for 30 s, systemd kills it and Restart=
# starts it again.
Type=notify
WatchdogSec=30s
User=jellyfin
Group=jellyfin
# For hardware transcoding: the GPU's device nodes.
SupplementaryGroups=render video
# /run/jellyfin (the socket), /var/lib/jellyfin, /var/cache/jellyfin and
# /var/log/jellyfin, created and owned by jellyfin.
RuntimeDirectory=jellyfin
RuntimeDirectoryMode=0750
StateDirectory=jellyfin
CacheDirectory=jellyfin
LogsDirectory=jellyfin
# Files the server makes are not readable by others. The socket's mode
# is set by --unix-socket-permissions, whatever the umask.
UMask=0027
# DATABASE_URL and the like; never in the unit itself.
EnvironmentFile=/etc/foxden/environment
ExecStart=/usr/local/bin/foxden \
    --datadir /var/lib/jellyfin --cachedir /var/cache/jellyfin \
    --configdir /etc/jellyfin --logdir /var/log/jellyfin \
    --unix-socket --unix-socket-path /run/jellyfin/jellyfin.sock \
    --unix-socket-permissions 660 \
    --bind 127.0.0.1:8096
Restart=on-failure
# Until PostgreSQL is up (docs/postgresql.md).
RestartSec=5s
# A restart asked for from the dashboard: the server exits with 75 and
# systemd starts it afresh (ADR 0070).
RestartForceExitStatus=75
# Descriptors for 1024 connections, media files, ffmpeg and the
# database; the server raises its soft limit to this.
LimitNOFILE=65536

# Hardening. The server writes only its own directories; it also locks
# itself to them with Landlock (ADR 0070).
ReadWritePaths=/etc/jellyfin
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=read-only
PrivateTmp=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictSUIDSGID=yes
RestrictNamespaces=yes
RestrictRealtime=yes
LockPersonality=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
CapabilityBoundingSet=
# Netlink: the network interfaces, for the addresses the server gives
# clients.
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK

[Install]
WantedBy=multi-user.target
```

- `--unix-socket-permissions 660` and the `0750` directory let the
  `jellyfin` group in, and no one else. Add nginx's user to that group
  (`usermod -aG jellyfin www-data` on Debian and Ubuntu, `http` on
  Arch, `nginx` on Fedora and the nginx.org packages), then restart
  nginx. With `UMask=0027` the group can also read what the server
  writes (its logs, cache and data, but not its configuration files or
  password-reset PINs, which are 0600 whatever the umask); `UMask=0077`
  keeps that from nginx too.
- `Type=notify`: units ordered after this one start once it takes
  requests (listeners bound, database migrated), not as soon as the
  process exists; `systemctl start` waits for the same. The watchdog's
  pings come from the main runtime, so a stuck runtime stops them.
  Under the journal the console log leaves out timestamps and colour
  codes (journald adds its own time); the files in the log folder are
  unchanged.
- Not set on purpose: `PrivateDevices` (hides the GPU from
  transcoding), `MemoryDenyWriteExecute` (GPU drivers generate code at
  run time). PostgreSQL over its socket in `/run/postgresql` works
  under `ProtectSystem=strict`.
- `ConfigurationDirectory=` would make `/etc/jellyfin` root's, and the
  server writes its own settings there: hence `ReadWritePaths`.
- `--bind 127.0.0.1:8096` keeps the TCP listener off the network. Use
  `0.0.0.0:8096` if apps on the LAN should reach the server directly,
  or leave the option out for `InternalHttpPort` on all interfaces.
- The address the server gives clients (`LocalAddress` in
  `/System/Info/Public`, links in notifications) is the machine's own
  unless told otherwise. Set `EnablePublishedServerUriByRequest = true`
  in `network.toml` to answer with the address each request came in by
  (`https://media.example.com`), or give one address with
  `--published-server-url https://media.example.com`.
- Nothing goes in `KnownProxies`: forwarded headers are always trusted
  on the socket.

## nginx.conf: the whole server

These settings apply to every site nginx serves. Merge them into the
distribution's `nginx.conf`; module paths and `include` lines differ
between distributions.

```nginx
# /etc/nginx/nginx.conf
# Leave these two out with a distribution's brotli package.
load_module modules/ngx_http_brotli_filter_module.so;
load_module modules/ngx_http_brotli_static_module.so;

user www-data;                 # the distribution's nginx user
worker_processes auto;         # one per CPU (the default is 1)
worker_rlimit_nofile 65535;    # each proxied request holds two descriptors
# After a reload, old workers finish what they are serving: long
# direct streams over TCP, and without quic_bpf every QUIC connection.
# Cap the wait. A stream cut off then is resumed by most players with
# a byte range.
worker_shutdown_timeout 1m;
# eBPF routing of QUIC packets to the worker that owns the connection,
# so a client that changes address (Wi-Fi to mobile) keeps it; since
# 1.31.7 QUIC connections also survive reloads. Linux 5.7+, and nginx
# started as root (without the privilege it does not start).
quic_bpf on;

events {
    # Per worker, client and upstream connections together.
    worker_connections 8192;
}

http {
    include mime.types;
    default_type application/octet-stream;
    server_tokens off;

    # For files nginx sends itself (other sites; this one proxies
    # everything). `aio threads` needs nginx built --with-threads.
    sendfile on;
    tcp_nopush on;
    aio threads;

    # TLS: TLSRef (formerly Mozilla) guideline 6.0, "intermediate".
    # https://configurator.tlsref.org/ for other profiles. Before
    # OpenSSL 3.5, remove X25519MLKEM768: from the curves.
    ssl_protocols TLSv1.2 TLSv1.3;
    ssl_ecdh_curve X25519MLKEM768:X25519:prime256v1:secp384r1;
    ssl_ciphers ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305;
    ssl_prefer_server_ciphers off;
    ssl_session_cache shared:TLS:10m;
    ssl_session_timeout 1d;

    # HTTP/3: several packets per system call (Linux UDP_SEGMENT; turn
    # it off if HTTP/3 stalls on an unusual network card), and
    # address-validation tokens that stay valid across reloads.
    quic_gso on;
    quic_host_key /etc/nginx/quic_host.key;   # openssl rand 80 > ...; chmod 600

    # Compression of what nginx serves itself and of upstream answers
    # that arrive uncompressed (Foxden compresses its own). Level
    # 5: compressing as answers go out, where Brotli 11 costs about 60
    # times the CPU for 18 % less.
    brotli on;
    brotli_comp_level 5;
    brotli_min_length 512;
    brotli_types text/css text/plain text/xml application/javascript
                 application/json application/xml application/wasm
                 image/svg+xml application/vnd.apple.mpegurl;
    gzip on;
    gzip_comp_level 5;
    gzip_min_length 512;
    gzip_vary on;
    gzip_types text/css text/plain text/xml application/javascript
               application/json application/xml application/wasm
               image/svg+xml application/vnd.apple.mpegurl;

    # The WebSocket upgrade, passed on; every other request keeps an
    # empty Connection header, so upstream connections stay open.
    map $http_upgrade $connection_upgrade {
        default upgrade;
        ''      '';
    }

    include /etc/nginx/conf.d/*.conf;
}
```

Left out on purpose:

- OCSP stapling (`ssl_stapling`): Let's Encrypt ended OCSP in 2025, so
  its certificates carry no OCSP address and stapling does nothing.
- 0-RTT (`ssl_early_data`): requests sent in the first flight can be
  replayed, and the server does not answer `425 Too Early`. A sign-in
  or a playback report must not run twice. The gain is one round trip
  on a resumed connection.
- `quic_retry`: QUIC address validation costs an extra round trip on
  each new connection. nginx already limits what it sends to an
  unvalidated address (three times what it received). Turn it on if
  the server is attacked with spoofed packets.
- `multi_accept`, `use epoll`, `tcp_nodelay`, `keepalive_timeout`,
  `keepalive_requests`: the defaults are right.

## The site

```nginx
# /etc/nginx/conf.d/jellyfin.conf
upstream jellyfin {
    server unix:/run/jellyfin/jellyfin.sock;
    # Reused connections to the server (the default since 1.29.7, and
    # only for an upstream block: `proxy_pass http://unix:...` would
    # open a connection per request).
    keepalive 32;
}

server {
    listen 80;
    listen [::]:80;
    server_name media.example.com;
    return 308 https://$host$request_uri;
}

# Names nginx does not serve get no certificate and no proxying, over
# TCP and QUIC. reuseport, rcvbuf and sndbuf belong to the first listen
# of an address and port, here; other sites on 443 write
# `listen 443 quic;`. The buffers take effect up to
# net.core.rmem_max/wmem_max ("The system").
server {
    listen 443 ssl default_server;
    listen [::]:443 ssl default_server;
    listen 443 quic reuseport rcvbuf=7500000 sndbuf=7500000 default_server;
    listen [::]:443 quic reuseport rcvbuf=7500000 sndbuf=7500000 default_server;
    ssl_reject_handshake on;
}

server {
    listen 443 ssl;
    listen [::]:443 ssl;
    listen 443 quic;
    listen [::]:443 quic;
    http2 on;
    http3 on;
    server_name media.example.com;

    ssl_certificate /etc/letsencrypt/live/media.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/media.example.com/privkey.pem;

    # Tell browsers HTTP/3 is here; `always` adds it to errors too.
    add_header Alt-Svc 'h3=":443"; ma=86400' always;
    add_header Strict-Transport-Security "max-age=63072000; includeSubDomains" always;

    # Uploads (images arrive as base64) may be up to 30 000 000 bytes;
    # the server limits every other route's body itself (deployment.md).
    client_max_body_size 30m;

    # Before 1.29.7 needed for keepalive; harmless after.
    proxy_http_version 1.1;

    # All proxy headers here, at server level. A proxy_set_header (or
    # add_header) inside a location replaces every one inherited from
    # here, so locations below set none.
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $connection_upgrade;
    proxy_set_header Host $host;
    # One proxy, at the edge: the client's address, not a list it could
    # have written itself.
    proxy_set_header X-Forwarded-For $remote_addr;
    # https here also makes the web client's cookies Secure.
    proxy_set_header X-Forwarded-Proto $scheme;
    # With the port: HTTP/3 clients send :authority, which nginx does not
    # turn into a Host header, and $host has no port. The server leaves
    # out 443 for https. If a router forwards another public port here,
    # write that port instead.
    proxy_set_header X-Forwarded-Host $host:$server_port;

    # Streams go straight through: nothing spooled to disk, a seek is
    # a new byte range. Uploads too. The server is asynchronous and the
    # socket is local, so buffering gains nothing.
    proxy_buffering off;
    proxy_request_buffering off;
    # A transcode may take a while to produce the next segment. A
    # paused player is cut off after send_timeout (60 s) and resumes
    # with a byte range, as with Jellyfin.
    proxy_read_timeout 300s;
    proxy_send_timeout 300s;

    location / {
        proxy_pass http://jellyfin;
    }

    # The WebSocket (clients use /socket; the server takes it on any
    # path, and the headers above carry it anywhere). Browsers open it
    # over HTTP/1.1: nginx does not offer WebSockets over HTTP/2 or 3.
    # The server asks clients for a keep-alive every 60 seconds; the
    # hour covers those that send none.
    location /socket {
        proxy_pass http://jellyfin;
        proxy_read_timeout 1h;
        proxy_send_timeout 1h;
    }
}
```

Renew certificates with a reload, or nginx keeps the old one: with
certbot, `--deploy-hook "systemctl reload nginx"`.

Not used:

- `proxy_http_version 2` (nginx 1.29.4+, to the server's cleartext
  HTTP/2): it cannot carry the WebSocket, and its source shows no
  multiplexing of requests on one upstream connection, so it gains
  nothing over keepalive HTTP/1.1 on a local socket.
- Compressing the server's answers again: the server compresses its
  own JSON, HTML, JavaScript, WebAssembly and playlists (Brotli, zstd
  or gzip, level 5) and never media. nginx passes them through
  untouched (it does not compress an answer twice).
- `proxy_cache`: the server marks the web client's assets immutable
  and images cacheable, and browsers and apps cache them. A proxy cache
  in front also needs care around per-user answers.

## The system

QUIC runs over UDP. Open UDP 443 in the firewall and any router port
forward, next to TCP 443: without it, browsers silently stay on HTTP/2.

```ini
# /etc/sysctl.d/90-nginx.conf
# Room for the QUIC socket buffers the listen lines ask for (the
# kernel caps them here). 7500000 is quic-go's figure; nginx.org gives
# none.
net.core.rmem_max = 7500000
net.core.wmem_max = 7500000
# Optional: BBR for TCP (HTTP/1.1 and HTTP/2) on lossy or long paths,
# with the fq queueing it paces through. A common recommendation, not
# nginx's, and host-wide (PostgreSQL's connections too). QUIC has its
# own congestion control.
net.core.default_qdisc = fq
net.ipv4.tcp_congestion_control = bbr
```

Apply with `sysctl --system`. `default_qdisc` applies to interfaces set
up afterwards: reboot, or `tc qdisc replace dev <interface> root fq`.
`net.core.somaxconn` needs no change: it is 4096 since Linux 5.4, above
nginx's backlog of 511. `worker_rlimit_nofile` raises nginx's own file
limit, so nginx's unit needs no `LimitNOFILE` (Foxden's has one, above).

## Checking

```sh
nginx -t && systemctl reload nginx
curl -sI https://media.example.com/health | grep -i alt-svc
curl --http3-only -s -o /dev/null -w '%{http_version} %{http_code}\n' \
    https://media.example.com/health                 # 3 200
curl -s https://media.example.com/System/Info/Public # LocalAddress
```

In a browser, the developer tools' network panel shows `h3` in the
protocol column from the second page on (the first learns of HTTP/3
from `Alt-Svc`).

## nginx over TCP

When nginx runs on another host, the socket is out of reach. Point the
upstream at the server's TCP listener, and on the server's side:

- bind it where nginx reaches it (`--bind 0.0.0.0:8096`, or the
  address of the network the two share), and
- add nginx's address to `KnownProxies` in `network.toml` (forwarded
  headers from other addresses are ignored; a proxy on the same host
  over loopback is trusted without it).

The hop between the two is plain HTTP, carrying access tokens: keep it
on a network only the two hosts share.

```nginx
upstream jellyfin {
    server 192.0.2.10:8096;
    keepalive 32;
}
```

The rest of the site stays as above.
