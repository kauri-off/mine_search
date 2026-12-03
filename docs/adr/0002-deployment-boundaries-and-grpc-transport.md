# ADR 0002 Deployment boundaries and gRPC transport

Status: Accepted

## Database and stack updates

Run one backend against a SQLite database on a local filesystem. Bind-mount the database directory so SQLite can create its journal files beside the database. Keep the directory writable by the backend UID and GID. Use the worker Compose profile when the deployment needs a worker.

The backend runs embedded database migrations before listening. Production callers acquire pooled connections through the five-second timeout in `DatabaseWrapper::conn()`. SQLite WAL allows readers and a writer to make progress concurrently. SQLite serializes writers, and worker results can be retried or replayed after a failed write.

The backend bundles SQLite to provide FTS5 for its startup migrations across build targets. The Rust builder and runtime images use the same Debian release to satisfy the binaries' glibc requirements.

Stack updates require an operator to run [the Compose update procedure](../../README.md#updates-and-maintenance). The stack has no container with Docker socket access. The panel links to the operator procedure. The deprecated `api.Api/TriggerUpdate` RPC retains its name and request and response types for old clients and returns `UNIMPLEMENTED` to authenticated callers.

## gRPC and authentication

The tonic listener accepts HTTP/1 with a gRPC-Web layer for the browser API, and HTTP/2 for native gRPC. Each application API method other than login requires a bearer JWT in `authorization` metadata. Authenticated dashboard streams end when the JWT used to open them expires. An empty `[backend].jwt_secret` generates a fresh secret on each startup and invalidates existing sessions. Set a stable secret for production. The native worker service requires a token shared with `[worker].token`. A development deployment can explicitly opt out by setting `[backend].allow_insecure_workers = true` while leaving the token empty.

Put public application API traffic behind a trusted proxy that overwrites `X-Real-IP` with the immediate client’s address. The backend accepts that header as the login throttle key, so keep its listener private to prevent callers from choosing the key themselves. The browser route preserves upstream hops in `X-Forwarded-For`. Without usable `X-Real-IP`, use the transport address or an unknown-client bucket. Once the limiter reaches its key limit, new identities share a rate-limited overflow bucket.

nginx disables response buffering on the gRPC-Web route so streaming updates reach the browser as the backend sends them. The proxy also disables its aggregate request-body cap on the worker route. Counting bytes across a long-lived worker session would eventually disconnect a healthy worker. Tonic instead caps individual messages at 4 MiB decoded and 16 MiB encoded. The import CLI batches its requests under the application API’s decode cap. Per-connection concurrency and TCP and HTTP/2 keepalives bound work and reclaim dead peers. Apply timeouts at the endpoint or proxy where needed and omit an overall tonic request timeout so long-lived worker sessions and target streams can complete.

## Browser assets

A tab can request a versioned chunk removed by a newer build. Return 404 for missing chunks so the browser receives a load error. Revalidate `index.html` so a reload can find the current chunks, and cache existing versioned assets as immutable. The frontend rate-limits reloads triggered by Vite’s preload error in each tab.
