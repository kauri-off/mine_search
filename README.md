# <img src="frontend/public/favicon.png" width="32" height="32"> MineSearch

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](https://www.gnu.org/licenses/gpl-3.0)

**MineSearch** is a powerful search engine for Minecraft servers. It scans and indexes active servers and nicknames so you can easily find a server and analyze its data.

> [!CAUTION]
> RUNNING THE WORKER MAY RESULT IN YOUR SERVER BEING BLOCKED DUE TO ABUSIVE SCANNING ACTIVITIES. MAKE SURE YOU UNDERSTAND THE RISKS INVOLVED.

# Installation

## Prerequisites

- [Docker](https://docs.docker.com/get-docker/) with Docker Compose

## 1. Clone the repository

```bash
git clone https://github.com/kauri-off/mine_search.git
cd mine_search
```

## 2. Configure environment

Copy the example configs and fill in your values. The backend reads `config.toml`
(`[database]` + `[backend]`). The worker reads `worker-data/worker.toml`
(`[worker]`) and rewrites it when retuned from the UI. Its pending results live
in `worker-data/outbox.log`. The backend stores accepted names and settings in
PostgreSQL and replays them when the same worker ID reconnects.

```bash
cp config.example.toml config.toml
mkdir -m 700 worker-data
install -m 600 worker.example.toml worker-data/worker.toml
cp .env.example .env
```

Generate a separate random value (`openssl rand -hex 32`) for each secret below. Do not start the stack with the `change_me` placeholders.

Edit `config.toml` — set `[database].url`, `[backend].password`, `[backend].jwt_secret`, `[backend].worker_token`, and `[backend].watchtower_token`.
Edit `worker-data/worker.toml` — set `[worker].backend_url` and `[worker].token` (the token must match `[backend].worker_token`).
Edit `.env` — set `POSTGRES_PASSWORD` (matching `[database].url`) and `WATCHTOWER_HTTP_API_TOKEN` (matching `[backend].watchtower_token`), plus `MINESEARCH_UID`/`MINESEARCH_GID` to the output of `id -u` / `id -g`.

The backend and worker run as `MINESEARCH_UID` and `MINESEARCH_GID`. That user must be able to read `config.toml` and own the writable `worker-data/` directory and its files. Keep the directory private with mode `0700` and the config files with `chmod 600 config.toml worker-data/worker.toml`. Compose mounts the entire `worker-data/` directory, so keep its contents limited to files the worker needs.

> [!IMPORTANT]
> The `POSTGRES_USER`, `POSTGRES_PASSWORD`, and `POSTGRES_DB` values in `.env` are only applied **on first container creation**. If you change the password after the database volume already exists, you must update it manually inside the container:
>
> ```sql
> ALTER ROLE <user> WITH PASSWORD 'new_password';
> ```

## 3. Start

```bash
docker compose up -d
```

The backend automatically runs any pending database migrations on startup. The app will be available at `http://localhost:8080`.

If your worker already uses `worker-data/`, upgrade with `git pull && docker compose pull && docker compose up -d`. If it still uses a top-level `worker.toml` and a Docker volume, migrate its data first.

## Migrate an existing Compose worker

Run the migration from the deployment directory after updating the checkout and before bringing up the new stack. Use the same Compose project name and any `-f` options you normally use. In a local override such as `docker-compose-local.yml`, remove the old worker mounts targeting `/app/data` and `/app/data/worker.toml` so Compose uses the new directory mount. Leave any separate mounts the worker still needs, such as a TLS CA.

Pause host and UI edits during the migration. If the old worker is still running, save its view of `worker.toml` before stopping it. A previous atomic host save can leave the container reading an older inode with newer worker-side edits. This comparison keeps both files private.

```bash
worker_snapshot=$(mktemp)
docker compose exec -T worker cat /app/data/worker.toml > "$worker_snapshot" &&
  cmp ./worker.toml "$worker_snapshot"
```

If the files differ, review the copies privately. Use `export LEGACY_WORKER_CONFIG="$worker_snapshot"` if the container copy has the settings and worker ID you want to keep. You can also set `LEGACY_WORKER_CONFIG` to a merged copy. If the old container is already gone, set `LEGACY_WORKER_VOLUME` to the verified name of its existing Docker volume, usually `<project>_worker-data`.

Run the following in Bash as the host account configured by `MINESEARCH_UID` and `MINESEARCH_GID`. It stages the existing config and outbox, then installs the directory after both copies succeed.

```bash
(
  set -eu
  umask 077
  if [ -e ./worker-data ] || [ -L ./worker-data ]; then
    printf 'worker-data already exists. Verify its contents before continuing.\n' >&2
    exit 1
  fi
  worker_config=${LEGACY_WORKER_CONFIG:-./worker.toml}
  test -s "$worker_config"

  docker compose stop watchtower worker
  legacy_volume=${LEGACY_WORKER_VOLUME:-}
  if [ -z "$legacy_volume" ]; then
    legacy_worker=$(docker compose ps -aq worker)
    legacy_volume=$(docker inspect --format '{{range .Mounts}}{{if and (eq .Type "volume") (eq .Destination "/app/data")}}{{.Name}}{{end}}{{end}}' "${legacy_worker:?}")
  fi
  docker volume inspect "${legacy_volume:?}" >/dev/null
  helper_image=$(docker compose config --images postgres)

  staging=$(mktemp -d ./.worker-data-migrate.XXXXXX)
  printf 'Staging worker data in %s\n' "$staging"
  install -m 600 "$worker_config" "$staging/worker.toml"
  docker run --rm --pull=never --network none --read-only --user 0:0 \
    --mount "type=volume,source=$legacy_volume,target=/legacy,readonly" \
    --entrypoint sh "$helper_image" -eu -c '
      if [ -e /legacy/outbox.log ] || [ -L /legacy/outbox.log ]; then
        test -f /legacy/outbox.log
        cat /legacy/outbox.log
      fi
    ' > "$staging/outbox.log"
  mv -T -n -- "$staging" ./worker-data
  test ! -d "$staging"
)
```

If you stored files referenced by `worker.toml` directly in the old volume, copy them into `worker-data/` at the same relative paths before starting. Then run `docker compose pull && docker compose up -d` and confirm the worker reconnects with its existing ID and settings.

The old config, Docker volume, and any outbox recovery files in that volume remain available. Once the worker starts on the new layout, `worker-data/` holds the current config and queue. Keep that directory mount if you roll back images or Compose settings. Restoring the old split mounts requires stopping the worker and copying the current config and outbox back before restarting, since the originals are now a snapshot from before migration.

## Runtime tests

CI runs the backend and worker runtime tests with loopback services and synthetic data, including historical database upgrades, result replay, and worker configuration persistence.

The persistence test truncates tables. Use only a fresh, disposable database for these commands. From the repository root, run the following in Bash with Docker, Rust 1.93.1, and the PostgreSQL client development libraries (`libpq-dev` on Ubuntu).

```bash
(
  set -e
  test_db=$(docker run --rm --detach --publish 127.0.0.1::5432 \
    --env POSTGRES_USER=minesearch_test \
    --env POSTGRES_PASSWORD=minesearch_test \
    --env POSTGRES_DB=minesearch_test \
    postgres:18@sha256:e3d24f6906d0760bf4da0dae872415391ededefad23fd471c47dc53b0ddf3c42)
  trap 'docker stop "$test_db" >/dev/null' EXIT

  for attempt in {1..30}; do
    docker exec "$test_db" pg_isready -h 127.0.0.1 -U minesearch_test -d minesearch_test >/dev/null && break
    sleep 1
  done
  docker exec "$test_db" pg_isready -h 127.0.0.1 -U minesearch_test -d minesearch_test
  db_address=$(docker port "$test_db" 5432/tcp)
  test_database_url="postgresql://minesearch_test:minesearch_test@${db_address:?}/minesearch_test"

  TEST_DATABASE_URL="$test_database_url" cargo test -p backend --locked runtime_ -- --ignored --test-threads=1
  cargo test -p worker --locked runtime_
  TEST_DATABASE_URL="$test_database_url" cargo test -p backend --locked persistence_and_queries_against_real_postgres
)
```

## Network exposure

| Port    | Purpose                                     | Default                     |
| ------- | ------------------------------------------- | --------------------------- |
| `8080`  | Web panel and gRPC-web API over plain HTTP  | All interfaces (`APP_BIND`) |
| `50051` | Native gRPC for remote workers and `masscan_wrapper`, plaintext | All interfaces (`WORKER_GRPC_BIND`) |

Neither port is encrypted by default, so passwords and tokens are sent in clear text. For anything beyond localhost, put HTTPS in front of `8080`, and either enable TLS on `50051` (mount a certificate and follow the comments in `nginx.conf`) or set `WORKER_GRPC_BIND=127.0.0.1` if you have no remote workers.

## Screenshots

![Dashboard](dashboard.png)
![Server Details](server.png)
![Stats](stats.png)
![Workers](workers.png)

## masscan_wrapper

> **Linux only** — `masscan` requires raw socket access and is only supported on Linux.

`masscan_wrapper` is a CLI utility (written in Rust) that reads a `masscan` grepable output file and asks a chosen worker to scan the discovered IPs over gRPC.

### Prerequisites

- Linux
- [Rust / Cargo](https://rustup.rs/) installed
- [`masscan`](https://github.com/robertdavidgraham/masscan) installed (`sudo apt install masscan` or equivalent)

### Build

```bash
cd masscan_wrapper
cargo build --release
# Binary will be at: ./target/release/masscan_wrapper
```

### Usage

#### Step 1 — Scan for Minecraft servers with masscan

Run `masscan` against your target IP range and save the results in grepable (`-oG`) format:

```bash
sudo masscan <range> -p25565 --rate 10000 -oG output.txt
```

Replace `<range>` with the IP range you want to scan, e.g. `10.0.0.0/8`.

#### Step 2 — Import results into the API

```bash
./target/release/masscan_wrapper \
  --endpoint https://example.com:50051 \
  --password <your-password> \
  --worker <worker-id> \
  --file output.txt
```

| Flag         | Short | Description                                                        |
| ------------ | ----- | ------------------------------------------------------------------ |
| `--endpoint` | `-e`  | Native gRPC endpoint (e.g. `https://example.com:50051`), not `8080` |
| `--password` | `-p`  | API login password                                                 |
| `--worker`   | `-w`  | ID of the worker that should run the scans                         |
| `--file`     | `-f`  | Path to the masscan `-oG` output file                              |

The password is visible to other local users in the process list while the tool runs.

The tool will:

1. Log in to the API using the provided password.
2. Parse the masscan output file and extract all discovered IPs.
3. Show you how many IPs were found and prompt for confirmation before importing.
4. Send the IP list to the backend for the chosen worker to scan.

#### Example session

```
[*] Connecting to https://example.com:50051...
[*] Logging in...
[+] Logged in successfully.
[*] Reading masscan output from output.txt...
[+] Found 42 IPs.

Add these 42 IP(s) to https://example.com:50051? [y/N] y
[*] Done.
```

### Notes

- The wrapper expects masscan output in **grepable format** (`-oG`). Other output formats (JSON, XML, binary) are not supported.
- Masscan must be run as **root** (or with `sudo`) because it requires raw socket access.
- Rate (`--rate`) controls packets per second — adjust based on your network and target. High rates may trigger network alarms or cause packet loss.

## License

This project is licensed under the GNU General Public License v3.0. See the [LICENSE](LICENSE) file for details.
