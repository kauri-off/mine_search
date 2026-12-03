# Deployment guide

[Quick start](../README.md#quick-start) · [Update containers](../README.md#updates-and-maintenance)

| Task | Section |
| --- | --- |
| Prepare an update | [Back up before an update](#back-up-before-an-update) |
| Expose the panel or connect a remote worker | [Network access](#network-access) |
| Move an existing PostgreSQL catalog to SQLite | [Import a PostgreSQL catalog](#import-a-postgresql-catalog) |
| Remove unattended updates from an older deployment | [Retire Watchtower](#retire-watchtower) |
| Switch from a single-file worker config mount | [Migrate the worker directory](#migrate-the-worker-directory) |

## Back up before an update

Review the target revision before updating. The backend applies SQLite migrations at startup.

| Data | Backup |
| --- | --- |
| SQLite catalog | Use SQLite’s `.backup` command on a live database, or stop `backend` and copy `backend-data/`. |
| Bundled worker | Back up `worker-data/`. It holds `worker.toml` and the pending results in `outbox.log`. |

To deploy an exact version, use a Compose override with image digests from the chosen [Docker Image CI](https://github.com/kauri-off/mine_search/actions/workflows/docker-image.yml) run. The workflow publishes the worker, backend, and frontend `latest` tags separately.

## Network access

| Service | Default host bind | `.env` setting |
| --- | --- | --- |
| Web panel and gRPC-Web API | `127.0.0.1:8080` | `APP_BIND` |
| Native gRPC for remote workers and the import CLI | `127.0.0.1:50051` | `WORKER_GRPC_BIND` |
| Bundled worker → backend | `http://backend:3000` (Compose network) | `[worker].backend_url` in `worker.toml` |

Review existing `.env` files for `0.0.0.0` from older examples. Set a specific host interface address to publish a port externally. Use plaintext externally only on a trusted network. Scan only networks you have permission to scan.

### HTTPS for the panel

| Where | Settings |
| --- | --- |
| `.env` | Keep `APP_BIND=127.0.0.1`. |
| HTTPS proxy on the Compose host | Forward the whole site to `http://127.0.0.1:8080` through the same HTTPS origin. Disable response buffering on `/api.Api/`. Overwrite `X-Real-IP` with the connecting client's address. For host nginx, use `proxy_set_header X-Real-IP $remote_addr;` in the proxy location. |
| Bundled nginx HTTP server block | Set `real_ip_header X-Real-IP;` and set `set_real_ip_from` to the single trusted proxy peer address. Check the bundled nginx access log for the address, which can be the Docker bridge gateway. |

Restrict panel access to the host proxy so callers cannot choose their own login throttle key. [nginx real IP module](https://nginx.org/en/docs/http/ngx_http_realip_module.html)

### TLS for native gRPC

1. Put the certificates in `certs/` and add a `./certs:/certs:ro` mount to the Compose `nginx` service. Allow container UID `101` to read the certificates and private key, and restrict access to the key.
2. In the native gRPC server block in `nginx.conf`, replace `listen 50051;` with the following and keep `http2 on;`.

   ```nginx
   listen 50051 ssl;
   ssl_certificate /certs/server.pem;
   ssl_certificate_key /certs/server.key;
   ssl_protocols TLSv1.2 TLSv1.3;
   ```

3. Set `WORKER_GRPC_BIND` to the host interface reachable by remote workers and apply the changes.

   ```bash
   docker compose up -d --wait --no-deps --force-recreate nginx
   ```

4. Configure the clients. Use the DNS name on the certificate for `<host>`.

   | Client | Settings |
   | --- | --- |
   | Remote worker | Set `[worker].backend_url` to `https://<host>:50051`. For a private CA, make the CA bundle available in the worker container and set `[worker].tls_ca` to its absolute container path. Set `[worker].name` if you need an initial display name. |
   | Import CLI | Pass `--endpoint https://<host>:50051` and use a certificate trusted by its WebPKI root store. |

Keep `[backend].tls_cert` and `[backend].tls_key` unset when nginx terminates TLS with the bundled configuration. To enable TLS on the private backend listener, set both paths and configure nginx and the worker to use TLS and trust that certificate.

## Import a PostgreSQL catalog

1. **Export PostgreSQL.** Stop the old backend and worker before taking the final dump. Use a UTF-8 plain SQL dump (`pg_dump` or `pg_dumpall`) with text `COPY` blocks. The importer accepts `.sql` and `.sql.gz` from the July 2026 join-status and MOTD schema onward.
2. **Import into SQLite.** Create `backend-data/` as in [Quick start](../README.md#quick-start). The destination file must be absent. Use Python 3.11 or newer with SQLite FTS5 and the trigram tokenizer.

   ```bash
   python3 scripts/import_postgres_dump.py /path/to/backup.sql.gz backend-data/minesearch.sqlite3
   ```

3. **Switch MineSearch to SQLite.** In `config.toml`, remove `url` from `[database]` and set `path` there.

   ```toml
   [database]
   path = "/app/data/minesearch.sqlite3"
   ```

   Update backend and frontend together. Server detail links and gRPC detail and update requests use the numeric server ID. Verify the panel before removing the original dump or PostgreSQL volume.

The importer reads the dump without executing SQL. It preserves IDs, sequence positions, and timestamps, deduplicates favicons, clamps negative player counts to zero, and validates SQLite integrity before publishing the database. For older dumps it derives the current counts from the latest stored snapshot.

## Retire Watchtower

If the old Compose file still defines Watchtower, remove its container before updating the checkout.

```bash
docker compose rm --stop --force watchtower
```

If you have already updated the Compose file, use `docker ps -a` with the `com.docker.compose.project` label for your deployment and `com.docker.compose.service=watchtower` to identify the old container. Remove it by ID with `docker rm -f <container-id>`.

| File | Remove |
| --- | --- |
| `.env` | `WATCHTOWER_HTTP_API_TOKEN` |
| `config.toml` | `watchtower_url`, `watchtower_token` |

## Migrate the worker directory

1. Stop the worker and copy its files out of the old mount.

   | File | Put it here |
   | --- | --- |
   | Existing `worker.toml` | `worker-data/worker.toml` to retain the worker ID and credentials |
   | Existing `outbox.log`, if present | `worker-data/outbox.log` before removing the old volume |
   | Files referenced by `[worker].exclude_file` or `[worker].tls_ca` | Copy them or point the settings to readable files. Relative exclusion paths resolve from the TOML directory. Use an absolute container path for the CA bundle. |

2. Give the worker UID and GID ownership of `worker-data/` and the copied files. The worker needs to create a temporary file and rename it over the TOML to persist configuration changes.
3. Remove the single-file mount from any Compose override, mount `worker-data/` at `/app/data`, and set `CONFIG_PATH=/app/data/worker.toml`.
4. For a full stack upgrade, continue with [Update containers](../README.md#updates-and-maintenance). If the running panel is already compatible, recreate only the worker using the local image.

   ```bash
   docker compose --profile worker up -d --wait --no-deps --pull never --force-recreate worker
   ```

   Verify that the worker reconnects. The backend restores saved settings for the same worker ID.
