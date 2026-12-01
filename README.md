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
(`[database]` + `[backend]`); the worker reads its own `worker.toml` (`[worker]`),
which it rewrites when retuned from the UI so those edits persist across restarts:

```bash
cp config.example.toml config.toml
cp worker.example.toml worker.toml
cp .env.example .env
```

Generate a separate random value (`openssl rand -hex 32`) for each secret below. Do not start the stack with the `change_me` placeholders.

Edit `config.toml` — set `[database].url`, `[backend].password`, `[backend].jwt_secret`, `[backend].worker_token`, and `[backend].watchtower_token`.
Edit `worker.toml` — set `[worker].backend_url` and `[worker].token` (the token must match `[backend].worker_token`).
Edit `.env` — set `POSTGRES_PASSWORD` (matching `[database].url`) and `WATCHTOWER_HTTP_API_TOKEN` (matching `[backend].watchtower_token`), plus `MINESEARCH_UID`/`MINESEARCH_GID` to the output of `id -u` / `id -g`.

The backend and worker run as `MINESEARCH_UID`, so that user must be able to read `config.toml` and write `worker.toml`. Keep both private with `chmod 600 config.toml worker.toml`.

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

To upgrade an existing checkout, run `git pull && docker compose pull && docker compose up -d`.

## Runtime tests

CI runs the ignored backend runtime tests, the worker runtime tests, and the PostgreSQL persistence and query test. These checks use loopback services and synthetic data. Expect four backend runtime tests, two worker runtime tests, and one persistence and query test to pass.

The persistence test truncates tables. Use only a fresh, disposable database for these commands. From the repository root, run the following in Bash with Docker, Rust 1.93.1, and the PostgreSQL client development libraries (`libpq-dev` on Ubuntu).

With `sccache` installed, set `RUSTC_WRAPPER=sccache` and `CARGO_INCREMENTAL=0` in your environment to reuse compiled dependencies as CI does.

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
