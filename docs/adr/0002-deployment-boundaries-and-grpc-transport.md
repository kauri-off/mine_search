# ADR 0002 Deployment boundaries and gRPC transport

Status: Accepted

## Database and stack updates

Pin PostgreSQL to a digest and exclude it from application updates. A database major upgrade needs a planned migration because the new server cannot open the prior major version’s data directory. PostgreSQL 18 keeps its versioned data directory under `/var/lib/postgresql`, so Compose mounts the volume at that parent directory. The image applies the `POSTGRES_*` settings upon initialization. Change the role with `ALTER ROLE` on an existing volume and update the application credentials to match.

The backend runs embedded database migrations before listening. Production callers acquire pooled connections through the five-second timeout in `DatabaseWrapper::conn()`. Bounding acquisition keeps an unreachable database from tying up request and result-processing tasks for the operating system’s full connection timeout. Worker results can be retried or replayed after a failed write.

Stack updates require an operator to run [the Compose update procedure](../../README.md#updates-and-maintenance). The stack has no container with Docker socket access. The panel links to the operator procedure. The deprecated `api.Api/TriggerUpdate` RPC retains its name and request and response types for old clients and returns `UNIMPLEMENTED` to authenticated callers.

## gRPC and authentication

The tonic listener accepts HTTP/1 with a gRPC-Web layer for the browser API, and HTTP/2 for native gRPC. Each application API method other than login requires a bearer JWT in `authorization` metadata. Authenticated dashboard streams end when the JWT used to open them expires. An empty `[backend].jwt_secret` generates a fresh secret on each startup and invalidates existing sessions. Set a stable secret for production. The native worker service requires a token shared with `[worker].token`. A development deployment can explicitly opt out by setting `[backend].allow_insecure_workers = true` while leaving the token empty.

Put public application API traffic behind a trusted proxy that overwrites `X-Real-IP` with the immediate client’s address. The backend accepts that header as the login throttle key, so keep its listener private to prevent callers from choosing the key themselves. The browser route preserves upstream hops in `X-Forwarded-For`. Without usable `X-Real-IP`, use the transport address or an unknown-client bucket. Once the limiter reaches its key limit, new identities share a rate-limited overflow bucket.

nginx disables response buffering on the gRPC-Web route so streaming updates reach the browser as the backend sends them. The proxy also disables its aggregate request-body cap on the worker route. Counting bytes across a long-lived worker session would eventually disconnect a healthy worker. Tonic instead caps individual messages at 4 MiB decoded and 16 MiB encoded. The import CLI batches its requests under the application API’s decode cap. Per-connection concurrency and TCP and HTTP/2 keepalives bound work and reclaim dead peers. Apply timeouts at the endpoint or proxy where needed and omit an overall tonic request timeout so long-lived worker sessions and target streams can complete.

## Configure remote TLS

The host publications for the panel on port 8080 and native gRPC on port 50051 default to `127.0.0.1`. For remote browser access, put an HTTPS reverse proxy on the Compose host and forward panel requests to `http://127.0.0.1:8080`. Leave `APP_BIND` on loopback. Forward the whole site through that HTTPS origin, including `/api.Api/`, and disable response buffering on the API route for gRPC-Web streaming.

Have the host reverse proxy overwrite `X-Real-IP` with the address of the client it accepted. For host nginx, set `proxy_set_header X-Real-IP $remote_addr;` in the proxy location. In the bundled nginx HTTP server block, set `real_ip_header X-Real-IP;` and `set_real_ip_from` to the single trusted proxy peer address as seen by the container. That peer can be the Docker bridge gateway. Check the bundled nginx access log to identify it on your host and keep the panel publication restricted to the host proxy. This keeps login limits per client and prevents public callers from supplying their own throttle key. [nginx real IP module](https://nginx.org/en/docs/http/ngx_http_realip_module.html)

### Configure native gRPC TLS

For remote workers, copy the certificates under `certs/` and mount `./certs:/certs:ro` in the Compose nginx service. In the native gRPC server block of `nginx.conf`, replace the existing `listen 50051` directive with the TLS listener and configure the certificate and key.

```nginx
listen 50051 ssl;
ssl_certificate /certs/server.pem;
ssl_certificate_key /certs/server.key;
ssl_protocols TLSv1.2 TLSv1.3;
```

Make the certificate and key readable by nginx’s container user (UID 101) and restrict access to the private key. Set `WORKER_GRPC_BIND` in `.env` to the host interface address reachable by the workers and apply the nginx changes with `docker compose up -d --no-deps nginx`. Set each remote worker’s `backend_url` to `https://<host>:50051`, using the DNS name on the certificate. For a private certificate authority, set `[worker].tls_ca` to a readable CA bundle, for example `/certs/ca.pem`, and make it available inside the worker container. The bundled worker reaches the backend directly at `http://backend:3000` on the Compose network. Set `[worker].name` if the deployment needs an initial display name.

For the import CLI, pass `--endpoint https://<host>:50051` and use a certificate trusted by its WebPKI root store.

Leave both `[backend].tls_cert` and `[backend].tls_key` unset for the bundled nginx proxy and worker configuration. To enable TLS on the backend listener, configure both paths and configure the worker and nginx to use TLS and trust the backend certificate. Startup fails when either path is configured alone. Keep the listener private in either mode because it serves both the worker service and the application API, including login. Route public native gRPC through the trusted proxy.
