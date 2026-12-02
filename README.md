# MineSearch

MineSearch indexes Minecraft servers and player names. Use the web panel to
search the catalog, inspect server details and manage workers.

## Quick start

Install Docker with Compose. For a fresh deployment, create the local config files.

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
| `config.toml` | Set `[backend].password`, `jwt_secret`, `worker_token` and `watchtower_token`. Match `[database].url` to the `POSTGRES_*` values in `.env`. |
| `worker-data/worker.toml` | Match `[worker].token` to `[backend].worker_token`. The example `backend_url` works for the bundled worker. |
| `.env` | Set `POSTGRES_PASSWORD`, match `WATCHTOWER_HTTP_API_TOKEN` to `[backend].watchtower_token`, and set `MINESEARCH_UID` and `MINESEARCH_GID` to `id -u` and `id -g` for the account that owns the config files and `worker-data/`. |

To limit access to this machine, set `APP_BIND` and `WORKER_GRPC_BIND` to
`127.0.0.1` in `.env` before starting.

```bash
docker compose up -d
```

The backend applies database migrations on startup. Open [the web panel](http://localhost:8080)
and sign in with `[backend].password`.

## Network access

| Port | Service | Bind variable |
| --- | --- | --- |
| `8080` | Web panel and gRPC-Web API | `APP_BIND` |
| `50051` | Native gRPC for remote workers and the import CLI | `WORKER_GRPC_BIND` |

Compose publishes both ports on all interfaces over plaintext by default. For
remote access, use HTTPS for the panel and follow the TLS settings for native
gRPC in the [deployment ADR](docs/adr/0002-deployment-boundaries-and-grpc-transport.md#configure-native-grpc-tls).
Scan only networks you have permission to scan.

## Updates and maintenance

For deployments already using `worker-data/`, update from the deployment directory.

```bash
git pull && docker compose pull && docker compose up -d
```

Keep `worker-data/` writable by the worker. It stores `worker.toml` and pending
results in `outbox.log`. The backend restores saved worker settings when the same
worker ID reconnects.

PostgreSQL applies `POSTGRES_*` only when initializing the volume. To change the
password on an existing volume, update the role with `ALTER ROLE` and keep `.env`
and `config.toml` in sync.

[Import CLI source](masscan_wrapper/) for existing Masscan `-oG` results.

## Local database tests

Use a disposable PostgreSQL instance for `TEST_DATABASE_URL`. The catalog persistence test applies migrations and truncates catalog tables in the database named by this URL.

## Screenshots

![MineSearch dashboard](dashboard.png)

[Server details](server.png) · [Statistics](stats.png) · [Workers](workers.png)

## License

[GNU General Public License v3.0](LICENSE)
