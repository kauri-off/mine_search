# ADR 0003 Catalog API contract

Status: Accepted

## Operator classifications

An operator sets `JoinStatus` independently of triage flags and the probe’s `requires_mods` field. Spoofable means a nickname can join without an authentication gate. Whitelist means a whitelist rejected access. Password refers to a server-side login or password plugin. Modded means the join is refused without required mods. Broken describes a responsive server that cannot be joined because it is broken or misconfigured. Diesel maps these variants to lowercase labels in the PostgreSQL `join_status` enum. Rolling back the introduction of `broken` maps affected rows to `undetermined` and rebuilds the enum because PostgreSQL provides no direct removal for an enum value.

## Filtering, sorting, and export

The catalog’s free-text search matches the IP, version name, or plain-text MOTD. The separate version filter matches a substring of the version name. Player search obtains `licensed` from the related server’s `is_online_mode`.

Store the original JSON chat tree for display and write a flattened MOTD column for indexing. PostgreSQL can then match substrings with `pg_trgm` GIN indexes without flattening every row in the backend. The migration leaves historical MOTDs empty until a re-probe refreshes the column. Its rollback preserves the extension so other objects, including player-name search, can still use it.

Use the same Diesel predicates for the dashboard, worker update targets, and export. The filter macro leaves its boxed expressions’ query source inferred at the call site so it can also accommodate a query over a join. Current callers filter the server table directly.

Ascending ping sorts missing values last. A client starts with no cursor and requests more results using the opaque `next_cursor` from the same sort. The legacy `offset_id` works with the default sort. A full page can yield a next cursor even when the subsequent page is empty.

CSV export reuses the catalog filters and streams in descending ID order. It ignores list pagination and sort fields. The default and maximum export size are 100,000 rows. Assemble the export by concatenating `csv` from each frame. The first frame holds the header.

## Time and retention

Server creation and update timestamps, snapshot timestamps, summary timestamps, and player last-seen values use RFC3339 strings. Summary sample bounds are optional when there are no samples. Snapshot-derived aggregates cover the stored history, which is pruned to the newest 100 samples per server.

The migration that clamps negative snapshot counts cannot reconstruct the original values. Its rollback leaves the repaired counts in place.

## Live server detail

Worker persistence and operator mutations publish affected row IDs through a bounded in-process broadcast. A detail stream yields an initial snapshot, reloads on invalidation for its row, and reloads immediately if it falls behind the broadcast. Missing notifications can coalesce intermediate states because each reload fetches current data. Row removal, stream closure, and expiration of the opening session can end the stream.
