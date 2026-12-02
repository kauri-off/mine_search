CREATE EXTENSION IF NOT EXISTS pg_trgm;

ALTER TABLE servers ADD COLUMN motd text NOT NULL DEFAULT '';

CREATE INDEX idx_servers_ip_trgm ON servers USING gin (ip gin_trgm_ops);
CREATE INDEX idx_servers_version_name_trgm ON servers USING gin (version_name gin_trgm_ops);
CREATE INDEX idx_servers_motd_trgm ON servers USING gin (motd gin_trgm_ops);
