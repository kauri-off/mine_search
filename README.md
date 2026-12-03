# MineSearch

MineSearch indexes Minecraft servers and player names. Use the web panel to
search the catalog, inspect server details and manage workers.

## Quick start

Install Docker Engine 28.0.0 or later with Compose. Older Engine versions can
expose loopback-published ports to hosts on the same local network.
[Docker port publishing](https://docs.docker.com/engine/network/port-publishing/)

For a fresh deployment, create the local config files.

```bash
git clone https://github.com/kauri-off/mine_search.git
cd mine_search

install -m 600 config.example.toml config.toml
install -m 600 .env.example .env
mkdir -m 700 backend-data
```

Replace the `change_me` values and set a stable JWT secret. Use `openssl rand -hex 32`
to generate a separate value for each secret, then reuse it wherever the table
requires a match.

| File | Settings |
| --- | --- |
| `config.toml` | Set `[backend].password`, `jwt_secret`, and `worker_token`. Set `[database].path` to the file inside the backend container. The example uses `/app/data/minesearch.sqlite3`. |
| `.env` | Set `MINESEARCH_UID` and `MINESEARCH_GID` to `id -u` and `id -g` for the account that owns `config.toml` and `backend-data/`. |

```bash
docker compose up -d
```

The backend applies database migrations on startup. Open [the web panel](http://127.0.0.1:8080)
and sign in with `[backend].password`.

The bundled worker joins the stack when you enable its Compose profile. To use
it, create the worker configuration, set `[worker].token` to the backend's
`worker_token`, and start the profile.

```bash
mkdir -m 700 worker-data
install -m 600 worker.example.toml worker-data/worker.toml
docker compose --profile worker up -d
```

## Import a PostgreSQL catalog

For a live PostgreSQL installation, stop the old backend and worker before
taking the final dump. Use a UTF-8 plain SQL dump with text `COPY` blocks from
`pg_dump` or `pg_dumpall`. Either an uncompressed file or `.sql.gz` works.
The importer supports MineSearch dumps with the July 2026 join-status and MOTD
schema and the subsequent PostgreSQL revisions in this repository.

Create `backend-data/` as in Quick start and run the importer while the
destination file is absent. Use Python 3.11 or newer linked to SQLite with FTS5
and the trigram tokenizer.

```bash
python3 scripts/import_postgres_dump.py /path/to/backup.sql.gz backend-data/minesearch.sqlite3
```

The importer decodes the dump without executing its SQL. It preserves server
and player IDs, sequence positions, and timestamps, deduplicates favicons,
and validates integrity before publishing the new SQLite file. For older
dumps, it reconstructs current server counts from the latest stored snapshot.
It clamps negative player counts to zero. Keep the original dump and
PostgreSQL volume until you have verified the imported catalog in the panel.

Replace the old `[database].url` setting with `[database].path`. Update the
backend and frontend together. With this release, server detail links use the
numeric server ID and gRPC detail and update requests identify the row by ID.

## Network access

| Port | Service | Bind variable |
| --- | --- | --- |
| `8080` | Web panel and gRPC-Web API | `APP_BIND` |
| `50051` | Native gRPC for remote workers and the import CLI | `WORKER_GRPC_BIND` |

Compose publishes both plaintext ports on `127.0.0.1` by default. Check
`APP_BIND` and `WORKER_GRPC_BIND` in an existing `.env`. Older examples set both
to `0.0.0.0`. Set either variable explicitly to a host interface address to
publish that port externally. Use plaintext externally only on a trusted
network. The bundled worker reaches `http://backend:3000` on the Compose
network independently of either host bind address.

Scan only networks you have permission to scan.

### HTTPS for the panel

Put an HTTPS reverse proxy on the Compose host. Keep `APP_BIND` on loopback
and forward the whole site to `http://127.0.0.1:8080` through the same HTTPS
origin. Disable response buffering on `/api.Api/` for gRPC-Web streaming.

Have the host proxy overwrite `X-Real-IP` with the address of the client it
accepted. For host nginx, set `proxy_set_header X-Real-IP $remote_addr;` in the
proxy location. In the bundled nginx HTTP server block, set
`real_ip_header X-Real-IP;` and configure `set_real_ip_from` with the single
trusted proxy peer address as seen by the container. Check the bundled nginx
access log for that address, which can be the Docker bridge gateway. Keep the
panel publication restricted to the host proxy so callers cannot choose their
own login throttle key.
[nginx real IP module](https://nginx.org/en/docs/http/ngx_http_realip_module.html)

### TLS for native gRPC

For remote workers, place the certificates under `certs/` and mount
`./certs:/certs:ro` in the Compose nginx service. In the native gRPC server
block of `nginx.conf`, replace `listen 50051;` with the TLS listener and add
the certificate settings. Keep the existing HTTP/2 setting.

```nginx
listen 50051 ssl;
ssl_certificate /certs/server.pem;
ssl_certificate_key /certs/server.key;
ssl_protocols TLSv1.2 TLSv1.3;
```

Give nginx's container user (UID 101) read access to the certificate and key
and restrict access to the private key. Set `WORKER_GRPC_BIND` in `.env` to
the host interface reachable by the workers. Apply the nginx changes with
`docker compose up -d --no-deps nginx`.

Set each remote worker's `backend_url` to `https://<host>:50051`, using the DNS
name on the certificate. For a private certificate authority, make its CA
bundle available inside the worker container and set `[worker].tls_ca` to its
path. Set `[worker].name` if the deployment needs an initial display name.
For the import CLI, pass `--endpoint https://<host>:50051` and use a certificate
trusted by its WebPKI root store.

Leave both `[backend].tls_cert` and `[backend].tls_key` unset with the bundled
proxy and worker configuration. To enable TLS on the backend listener, set
both paths and configure the worker and nginx to use TLS and trust the backend
certificate. The backend requires both settings when either is set. Keep the
backend listener private and route public native gRPC through the trusted proxy.

## Updates and maintenance

Stack updates are operator-managed. Watchtower and its unattended updates are
retired. When upgrading an existing deployment, stop and remove Watchtower
from the deployment directory while the old Compose file still defines it.

```bash
docker compose rm --stop --force watchtower
```

If you already replaced the Compose file, find the old container with
`docker ps -a` using the `com.docker.compose.project` label for your deployment
and `com.docker.compose.service=watchtower`, then remove that container by ID
with `docker rm -f`. Delete `WATCHTOWER_HTTP_API_TOKEN` from `.env` and
`watchtower_url` and `watchtower_token` from `config.toml`.

Before updating, review the target revision and back up the SQLite database
and any `worker-data/`. Use SQLite’s `.backup` command for a live database,
or stop the backend and copy `backend-data/`. The backend applies schema
migrations at startup.

```bash
git pull --ff-only
git rev-parse HEAD
```

Wait for every job in [Docker Image CI](https://github.com/kauri-off/mine_search/actions/workflows/docker-image.yml)
to finish successfully for that revision before pulling its images. The worker,
backend, and frontend publish their `latest` tags separately. Use the commands
below only when that revision is the latest published one and no newer publish
is in progress. For exact version selection, use a Compose override with the
image digests from the chosen workflow run.

```bash
docker compose config --quiet &&
docker compose pull backend frontend nginx &&
docker compose up -d --wait --no-deps --pull never backend frontend nginx &&
docker compose ps
```

Verify panel sign-in. If the deployment uses the bundled worker, include
`--profile worker` and add `worker` to the service lists when pulling and
recreating containers, then verify reconnection.

Keep `worker-data/` writable by the worker. It stores `worker.toml` and pending
results in `outbox.log`. The backend restores saved worker settings when the same
worker ID reconnects.

For deployments with a single-file bind mount for `worker.toml`, stop the worker
before switching to the writable directory mount. Copy the existing TOML to
`worker-data/worker.toml` to retain its worker ID and credentials. If the old
worker data volume contains an `outbox.log`, copy it to `worker-data/outbox.log`
before removing the volume. Copy any file referenced by `[worker].exclude_file`
or `[worker].tls_ca` from the old mount, or update those settings to point to
files the worker can read. Relative exclusion paths are resolved from the TOML
directory. Use an absolute container path for the CA bundle. Give the worker UID
and GID ownership of the copied files and directory. Remove the single-file
mount from any Compose override, mount `worker-data/` at `/app/data`, and set
`CONFIG_PATH=/app/data/worker.toml` before recreating the worker. Config
persistence requires a directory where the worker can create a temporary file
and rename it over the existing TOML.

[Import CLI source](masscan_wrapper/) for existing Masscan `-oG` results.

## Local database tests

Backend integration tests use temporary SQLite databases and apply the embedded migrations.

```bash
cargo test -p backend --locked
```

## Architecture

[Architecture decision records](docs/adr/README.md)

## Screenshots

![MineSearch dashboard](dashboard.png)

[Server details](server.png) · [Statistics](stats.png) · [Workers](workers.png)

## License

[GNU General Public License v3.0](LICENSE)
