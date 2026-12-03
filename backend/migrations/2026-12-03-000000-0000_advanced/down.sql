DROP TRIGGER advanced_address_changed;
DROP TRIGGER advanced_checks_prune;
DROP TABLE advanced_checks;
DROP TABLE advanced_queue;
ALTER TABLE players DROP COLUMN observed_at;
ALTER TABLE players DROP COLUMN observed_permission_level;
ALTER TABLE players DROP COLUMN manual_permission_level;
ALTER TABLE servers DROP COLUMN loader_evidence;
