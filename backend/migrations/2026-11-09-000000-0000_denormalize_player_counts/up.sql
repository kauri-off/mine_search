ALTER TABLE servers
    ADD COLUMN players_online smallint NOT NULL DEFAULT 0,
    ADD COLUMN players_max smallint NOT NULL DEFAULT 0;

UPDATE servers s
SET players_online = GREATEST(latest.players_online, 0),
    players_max = GREATEST(latest.players_max, 0)
FROM (
    SELECT DISTINCT ON (server_id) server_id, players_online, players_max
    FROM player_count_snapshots
    ORDER BY server_id, recorded_at DESC
) latest
WHERE latest.server_id = s.id;

UPDATE servers SET motd = regexp_replace(motd, '§.', '', 'g') WHERE motd LIKE '%§%';

DROP INDEX IF EXISTS idx_servers_ip;

CREATE INDEX idx_servers_players_online_id ON servers (players_online DESC, id DESC);
CREATE INDEX idx_servers_ping_id ON servers (ping ASC NULLS LAST, id DESC);
CREATE INDEX idx_servers_updated_at_id ON servers (updated_at DESC, id DESC);
CREATE INDEX idx_players_name_trgm ON players USING gin (name gin_trgm_ops);
