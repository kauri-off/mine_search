CREATE TABLE worker_desired_settings (
    worker_id BYTEA PRIMARY KEY,
    desired_name BYTEA,
    desired_config BYTEA,
    CHECK (desired_name IS NOT NULL OR desired_config IS NOT NULL)
);
