# MineSearch

Search Minecraft servers and player names, inspect server details, and manage workers from the web panel.

| I want to… | Go to |
| --- | --- |
| Update a running deployment | [Update containers](#updates-and-maintenance) |
| Install MineSearch | [Quick start](#quick-start) |
| Set up remote access, import PostgreSQL, or migrate an older deployment | [Deployment guide](docs/deployment.md) |
| See the web panel | [Screenshots](#screenshots) |

## Updates and maintenance

Run these steps from the existing deployment directory. Recreating the containers briefly interrupts service.

1. **Back up the deployment.** [Back up SQLite and worker data](docs/deployment.md#back-up-before-an-update). For a legacy installation, [remove Watchtower](docs/deployment.md#retire-watchtower) before updating the checkout.
2. **Update the checkout.** Wait for all [Docker Image CI](https://github.com/kauri-off/mine_search/actions/workflows/docker-image.yml) jobs for the printed commit to succeed before continuing. Use the commands below when that commit is the latest published one and no newer publish is in progress.

   ```bash
   git pull --ff-only && git rev-parse HEAD
   ```

3. **Prepare legacy data if needed.** Complete any applicable [PostgreSQL import](docs/deployment.md#import-a-postgresql-catalog) and [worker directory migration](docs/deployment.md#migrate-the-worker-directory) before recreating the stack.
4. **Pull images and recreate containers.** Run the command that matches your stack.

   **Panel only**

   ```bash
   docker compose up -d --wait --no-deps --pull always --force-recreate \
     backend frontend nginx
   ```

   **Panel and bundled worker**

   ```bash
   docker compose --profile worker up -d --wait --no-deps --pull always --force-recreate \
     backend frontend nginx worker
   ```

   `--pull always` fetches the configured images. `--force-recreate` replaces the listed containers even when the image IDs stay the same.

5. **Verify the update.** `docker compose ps` shows creation times and service status. `docker compose images` shows the image IDs in use. Sign in to the panel and, if enabled, check that the worker reconnects.

## Quick start

**Requires** Docker Engine 28.0.0 or later with Compose. [Docker port publishing](https://docs.docker.com/engine/network/port-publishing/)

1. **Prepare a new deployment.**

   ```bash
   git clone https://github.com/kauri-off/mine_search.git
   cd mine_search
   install -m 600 config.example.toml config.toml
   install -m 600 .env.example .env
   mkdir -m 700 backend-data
   ```

2. **Set credentials and file ownership.** Run `openssl rand -hex 32` separately for each secret.

   | File | Set |
   | --- | --- |
   | `config.toml` | Set `[backend].password`, `jwt_secret`, and `worker_token`. The example stores the catalog at `/app/data/minesearch.sqlite3` inside the container. |
   | `.env` | Set `MINESEARCH_UID` and `MINESEARCH_GID` to `id -u` and `id -g` for the owner of `config.toml` and `backend-data/`. |

3. **Start the panel.** Open [localhost:8080](http://127.0.0.1:8080) and sign in with `[backend].password`.

   ```bash
   docker compose up -d --wait
   ```

4. **Add the bundled worker if needed.**

   ```bash
   mkdir -m 700 worker-data
   install -m 600 worker.example.toml worker-data/worker.toml
   ```

   Set `[worker].token` in `worker-data/worker.toml` to the backend’s `worker_token`, then start the profile.

   ```bash
   docker compose --profile worker up -d --wait
   ```

Workers accept explicitly supplied private and loopback IPv4 targets, subject to their configured exclusions. For a containerized worker, `127.0.0.1` refers to the worker container itself. See [worker target admission](docs/adr/0007-worker-target-admission.md) for the discovery rules.

## Screenshots

![MineSearch dashboard](dashboard.png)

[Server details](server.png) · [Statistics](stats.png) · [Workers](workers.png)

## Development

| Task | Reference |
| --- | --- |
| Run backend integration tests with temporary SQLite databases | `cargo test -p backend --locked` |
| Understand architecture decisions | [Architecture decision records](docs/adr/README.md) |
| Import existing Masscan `-oG` results | [Import CLI source](masscan_wrapper/) |

[GNU General Public License v3.0](LICENSE)
