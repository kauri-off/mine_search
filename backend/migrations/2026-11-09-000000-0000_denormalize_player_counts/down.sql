DROP INDEX IF EXISTS idx_players_name_trgm;
DROP INDEX IF EXISTS idx_servers_updated_at_id;
DROP INDEX IF EXISTS idx_servers_ping_id;
DROP INDEX IF EXISTS idx_servers_players_online_id;

CREATE INDEX idx_servers_ip ON servers (ip);

ALTER TABLE servers DROP COLUMN players_max, DROP COLUMN players_online;
