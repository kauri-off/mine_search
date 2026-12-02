DROP INDEX IF EXISTS idx_servers_motd_trgm;
DROP INDEX IF EXISTS idx_servers_version_name_trgm;
DROP INDEX IF EXISTS idx_servers_ip_trgm;
ALTER TABLE servers DROP COLUMN IF EXISTS motd;
