# ADR 0003 Catalog API contract

Status: Accepted

## Operator classifications

An operator sets `JoinStatus` independently of triage flags and the probe’s `requires_mods` field. Spoofable means a nickname can join without an authentication gate. Whitelist means a whitelist rejected access. Password refers to a server-side login or password plugin. Modded means the join is refused without required mods. Broken describes a responsive server that cannot be joined because it is broken or misconfigured. Store lowercase status labels with a SQLite check constraint.

A server address is unique by IP and port. Use the server ID for detail links, streams, and operator edits so separate servers on one IP have independent histories and classifications. Store each favicon by SHA-256 digest and reference it from the server row.

## Filtering, sorting, and export

The catalog’s free-text search matches the IP, version name, or plain-text MOTD. The separate version filter matches a substring of the version name. Player search obtains `licensed` from the related server’s `is_online_mode`.

Keep the original chat tree as valid JSON text and write a flattened MOTD for search. SQLite FTS5 with the trigram tokenizer indexes the server’s IP, version name, and MOTD and the player’s name. Triggers keep the indexes in sync with catalog mutations. Searches quote the input as literal text. Short terms use a Unicode case-insensitive substring scan.

Use the same Diesel predicates for the dashboard, worker update targets, and export.

Ascending ping sorts missing values last. A client starts with no cursor and requests more results using the opaque `next_cursor` from the same sort. The legacy `offset_id` works with the default sort. A full page can yield a next cursor even when the subsequent page is empty.

CSV export reuses the catalog filters and streams in descending ID order. It ignores list pagination and sort fields. The default and maximum export size are 100,000 rows. Assemble the export by concatenating `csv` from each frame. The first frame holds the header.

## Time and retention

Store server, snapshot, and player timestamps as integer microseconds since the Unix epoch. Serialize API timestamps as RFC3339 strings. Summary sample bounds are optional when there are no samples. Snapshot-derived aggregates cover the stored history, which is pruned to the newest 100 samples per server when a report adds a snapshot.

The PostgreSQL importer clamps negative historical snapshot counts to zero.

## Live server detail

Worker persistence and operator mutations publish affected row IDs through a bounded in-process broadcast. A detail stream yields an initial snapshot, reloads on invalidation for its row, and reloads immediately if it falls behind the broadcast. Missing notifications can coalesce intermediate states because each reload fetches current data. Row removal, stream closure, and expiration of the opening session can end the stream.
