# ADR 0002 Deployment boundaries and gRPC transport

Status: Accepted

## Database and stack updates

Pin PostgreSQL to a digest and exclude it from unattended updates. A database major upgrade needs a planned migration because the new server cannot open the prior major version’s data directory. PostgreSQL 18 keeps its versioned data directory under `/var/lib/postgresql`, so Compose mounts the volume at that parent directory. The image applies the `POSTGRES_*` settings upon initialization. Change the role with `ALTER ROLE` on an existing volume and update the application credentials to match.

The backend runs embedded database migrations before listening. Production callers acquire pooled connections through the five-second timeout in `DatabaseWrapper::conn()`. Bounding acquisition keeps an unreachable database from tying up request and result-processing tasks for the operating system’s full connection timeout. Worker results can be retried or replayed after a failed write.

Watchtower handles scheduled updates and the dashboard’s manual update request. The backend enables the manual path when both the private HTTP endpoint and its bearer token are configured. Its HTTP client omits the TLS features because this call stays on a dedicated Compose network. Watchtower may wait for image pulls and recreation, so the backend uses a five-second connect timeout and a ten-minute request timeout. Docker socket access gives the updater root-equivalent control of the host, so only the backend shares the updater network. After requesting the update, the dashboard polls the authenticated `Me` endpoint with a short deadline to detect when the backend is reachable again.

## gRPC and authentication

The tonic listener accepts HTTP/1 with a gRPC-Web layer for the browser API, and HTTP/2 for native gRPC. Each application API method other than login requires a bearer JWT in `authorization` metadata. Authenticated dashboard streams end when the JWT used to open them expires. An empty `[backend].jwt_secret` generates a fresh secret on each startup and invalidates existing sessions. Set a stable secret for production. The native worker service requires a token shared with `[worker].token`. A development deployment can explicitly opt out by setting `[backend].allow_insecure_workers = true` while leaving the token empty.

Put public application API traffic behind a trusted proxy that overwrites `X-Real-IP` with the immediate client’s address. The backend accepts that header as the login throttle key, so keep its listener private to prevent callers from choosing the key themselves. The browser route preserves upstream hops in `X-Forwarded-For`. Without usable `X-Real-IP`, use the transport address or an unknown-client bucket. Once the limiter reaches its key limit, new identities share a rate-limited overflow bucket.

nginx disables response buffering on the gRPC-Web route so streaming updates reach the browser as the backend sends them. The proxy also disables its aggregate request-body cap on the worker route. Counting bytes across a long-lived worker session would eventually disconnect a healthy worker. Tonic instead caps individual messages at 4 MiB decoded and 16 MiB encoded. The import CLI batches its requests under the application API’s decode cap. Per-connection concurrency and TCP and HTTP/2 keepalives bound work and reclaim dead peers. Apply timeouts at the endpoint or proxy where needed and omit an overall tonic request timeout so long-lived worker sessions and target streams can complete.

## Configure native gRPC TLS

For remote workers, copy the certificates under `certs/` and mount `./certs:/certs:ro` in the Compose nginx service. In the native gRPC server block of `nginx.conf`, replace the existing `listen 50051` directive with the TLS listener and configure the certificate and key.

```nginx
listen 50051 ssl;
ssl_certificate /certs/server.pem;
ssl_certificate_key /certs/server.key;
ssl_protocols TLSv1.2 TLSv1.3;
add_header Strict-Transport-Security "max-age=31536000" always;
```

Set the worker’s `backend_url` to `https://<host>:50051`. For a private certificate authority, set `[worker].tls_ca` to a readable CA bundle, for example `/certs/ca.pem`, and make it available inside the worker container. The bundled worker reaches the backend directly at `http://backend:3000` on the Compose network. Set `[worker].name` if the deployment needs an initial display name.

A deployment can configure `[backend].tls_cert` and `[backend].tls_key` to enable TLS on tonic’s listener. Doing so requires changing the bundled worker and nginx upstream routes that connect to that listener over plaintext. Configure those clients to use TLS and trust the backend certificate. Keep public application API traffic behind the trusted proxy and serve the browser panel over HTTPS.
