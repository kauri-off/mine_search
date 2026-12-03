# ADR 0004 Worker control and reporting

Status: Accepted

## Worker-initiated control

The backend owns the catalog database. Each worker opens a bidirectional `Session` to register, send heartbeats and probe results, and receive commands. The session replaced the `ping_requests` and `scan_targets` polling tables. It carries operator configuration and display-name changes alongside probe tasks and controls. Unspecified or unknown control values are treated as no-ops. Ping and scan requests target the selected worker. A batch uses its outer worker ID for every target.

`WorkerConfig` represents the live-editable subset of local worker settings. Workers read their own writable TOML file, choosing `--config`, then `CONFIG_PATH`, then `worker.toml` in the working directory. Reconnects report current runtime settings. The backend uses persisted desired overrides where present, falls back to the reported values, and sends the effective settings to the worker. The worker applies configuration in memory and retries persistence while connected and on reconnect. Worker info presents the desired or effective configuration. The backend records `last_seen_unix` in Unix seconds when a worker registers successfully, its heartbeat is accepted, or the registry marks it offline.

Persist operator overrides before publishing them in the registry or sending live commands. Serialize registration and edits per worker, and let an edit that has started finish even if the request is cancelled. Only the current session’s sender can update its heartbeat or mark it offline, so an old connection cannot change its replacement’s state. The worker saves a name override locally. An empty or omitted name clears it and the dashboard falls back to the worker ID for display. In the backend’s desired settings, SQL NULL means no override. A present, empty `SetName` means an explicit clear that continues to apply on reconnect.

When editing the worker TOML, abort on a failed read to protect its credentials. Write and sync a temporary file in the same directory, preserve the existing mode, and rename it over the original. If replacement fails, report the error and keep the original file intact. Deployments need a writable directory mount for this replacement. [Migration from a single-file mount](../deployment.md#migrate-the-worker-directory)

## Update targets and discovery filters

Workers request update targets from the backend through a separate server-streaming RPC. The backend sends the count of matching servers first, followed by one target per frame. Streaming avoids a table-sized gRPC message, and the count gives the progress display a denominator at the start of the cycle.

The first automatic cycle starts when updates are enabled and the worker has applied the session's initial `SetConfig`. That command follows registration and carries the effective settings. Each attempt stays with its ready session and reads the current settings when requesting targets. If the session is lost while discovery settles, the worker ends the attempt and resumes discovery. A manual trigger can run with updates disabled. An attempt that finds no ready session leaves the startup gate in place. After startup, cycles keep their configured interval and use a ten-second retry when the session is unavailable or the target request fails.

The backend translates the optional catalog filters into database predicates. An unset predicate means any value. `licensed` refers to `is_online_mode`. Join status uses the database enum labels, and free text matches IP, version, or MOTD. The local file stores these predicates under `[worker.update_filter]`.

Discovery applies a separate worker-side filter under `[worker.search_filter]` because a fresh probe only has login mode, mod requirements, and a player count. Login mode comes from the login handshake and `has_players` means the probe reports a count greater than zero. Serde ignores unknown keys in that table. The dashboard shares a form model across both paths, renders only supported discovery controls, and drops other fields when adapting the form to `DiscoveryFilter`. When reading discovery settings it resets unsupported fields to unconstrained. For optional protocol fields, UI `null` becomes omission on the wire. This keeps stored catalog predicates that have no effect at discovery time out of the protocol.

## Probe results and acknowledgments

A discovery requires the status and the login probe. Its result carries login data, and a discovery conflict refreshes availability, favicon, timestamp, and player counts while preserving the existing details refreshed by the update path. An update refreshes server details by IP and port and can carry login data if a login probe was requested and succeeded. Existing login details survive status-only updates. An offline report changes availability only when its address matches exactly one server. Older workers can omit the port.

Results use the [durable outbox and acknowledgment protocol](0006-durable-worker-results.md).

## Metrics

`servers_found` counts discovery outcomes during the worker process lifetime. Rates report probes per second, calculated from counter changes over the heartbeat period. Update progress reports probes processed and known targets in the current or most recent cycle. `last_update_unix` reports the last completed update cycle in Unix seconds, with zero meaning none has completed.
