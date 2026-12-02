-- See docs/adr/0006-durable-worker-results.md#delivery-and-acknowledgment
CREATE TABLE processed_results (
    result_id TEXT PRIMARY KEY,
    processed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_processed_results_processed_at ON processed_results (processed_at);
