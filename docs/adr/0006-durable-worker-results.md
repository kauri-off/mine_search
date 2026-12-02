# ADR 0006 Durable worker results

Status: Accepted

## Delivery and acknowledgment

Worker connectivity and database writes can fail independently. Assign stable UUIDs to results and attempt a synced journal append before live delivery. If the append fails, the worker keeps the result in memory, attempts live delivery, and retries journaling. A crash before the backend commits the report or the journal is repaired can lose the result. The worker uses the protobuf codec to store `WorkerMessage` payloads. Bound live delivery attempts so a stalled link cannot block probe tasks. The probe timeout covers the probe itself, and the result handoff runs separately so a completed probe can still reach storage.

Replay unacknowledged IDs on reconnect and during periodic sweeps. The backend’s bounded writer queue can reject a result when it fills. Pacing replays in 256-result batches with 250 ms between full batches reduces queue pressure. An acknowledgment can arrive after a replay batch collects its IDs, so the sender rechecks that each entry is still pending.

The backend discards reports with an omitted, empty, or whitespace-only result ID without acknowledging them. The worker session stays open for subsequent reports. Upgrade remote workers that predate the durable outbox before upgrading the backend.

Claim the result ID in `processed_results` in the same transaction as the database write. A completed transaction can be acknowledged even if a replay or a removed server leads to no changed row. Replaying a committed ID skips the mutation, including append-only player-count snapshots. An acknowledgment permits the worker to remove the pending entry. The worker appends an acknowledgment record without a dedicated disk sync. If that record is lost during a crash, the result can replay safely within the backend’s deduplication window.

The indexed ledger prunes immediately on backend startup and then hourly. The 48-hour backend retention exceeds the worker’s 24-hour outbox maximum age. Review both values together when changing either window.

## Journal consistency

Take the journal lock before changing the pending set so membership and recorded operations keep the same order. Use blocking disk operations that finish even if the calling async task is cancelled. On a partial write, truncate to the prior record boundary or require a rewrite before appending again. Replay stops at an incomplete record, so appending after one would hide later results. Reset the compaction counters after a failed compaction so every subsequent append does not immediately retry it. A maintenance timer handles journal repair.

A journal record consists of an operation byte, creation time in seconds encoded as little-endian `u64`, ID length as little-endian `u32`, ID bytes, payload length as little-endian `u32`, and payload bytes. Existing journals depend on that format.

## Shutdown

Fit shutdown within the default ten-second Docker stop grace period. The worker budgets up to four seconds for active probes within an eight-second total drain window.
