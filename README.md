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
mkdir -m 700 worker-data
install -m 600 worker.example.toml worker-data/worker.toml
```

Replace the `change_me` values and set a stable JWT secret. Use `openssl rand -hex 32`
to generate a separate value for each secret, then reuse it wherever the table
requires a match.

| File | Settings |
| --- | --- |
| `config.toml` | Set `[backend].password`, `jwt_secret` and `worker_token`. Match `[database].url` to the `POSTGRES_*` values in `.env`. |
| `worker-data/worker.toml` | Match `[worker].token` to `[backend].worker_token`. The example `backend_url` works for the bundled worker. |
| `.env` | Set `POSTGRES_PASSWORD` and set `MINESEARCH_UID` and `MINESEARCH_GID` to `id -u` and `id -g` for the account that owns the config files and `worker-data/`. |

```bash
docker compose up -d
```

The backend applies database migrations on startup. Open [the web panel](http://127.0.0.1:8080)
and sign in with `[backend].password`.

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

For remote access, terminate HTTPS for the panel and TLS over HTTP/2 for native
gRPC. See the [deployment ADR](docs/adr/0002-deployment-boundaries-and-grpc-transport.md#configure-remote-tls)
for both paths.
Scan only networks you have permission to scan.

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

Before updating, review the target revision and back up PostgreSQL and
`worker-data/`. The backend can apply schema migrations at startup.

```bash
git pull --ff-only
git rev-parse HEAD
```

Wait for every job in [Docker Image CI](https://github.com/kauri-off/mine_search/actions/workflows/docker-image.yml)
to finish successfully for that revision before pulling its images. The worker,
backend, and frontend publish their `latest` tags separately. Use the commands
below only when that revision is the latest published one and no newer publish
is in progress. For exact version selection, use a Compose override with the
three image digests from the chosen workflow run. Start with PostgreSQL healthy.

```bash
docker compose config --quiet &&
docker compose pull backend frontend worker nginx &&
docker compose up -d --wait --no-deps --pull never backend frontend worker nginx &&
docker compose ps
```

Verify panel sign-in and worker reconnection. These commands leave the pinned
PostgreSQL container out of the update. Plan PostgreSQL image upgrades separately
with a verified backup and, for major upgrades, a compatible migration procedure.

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

PostgreSQL applies `POSTGRES_*` only when initializing the volume. To change the
password on an existing volume, update the role with `ALTER ROLE` and keep `.env`
and `config.toml` in sync.

[Import CLI source](masscan_wrapper/) for existing Masscan `-oG` results.

## Local database tests

Use a disposable PostgreSQL instance for `TEST_DATABASE_URL` and give the test role permission to create databases. The catalog persistence test creates and migrates an isolated database, then drops it when the test ends.

```bash
cargo test -p backend --locked persistence_and_queries_against_real_postgres -- --ignored
```

## Screenshots

![MineSearch dashboard](dashboard.png)

[Server details](server.png) · [Statistics](stats.png) · [Workers](workers.png)

## License

[GNU General Public License v3.0](LICENSE)
