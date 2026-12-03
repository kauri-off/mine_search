ALTER TABLE servers ADD COLUMN loader_evidence INTEGER CHECK(loader_evidence BETWEEN 0 AND 2);
ALTER TABLE servers ADD COLUMN development_only INTEGER NOT NULL DEFAULT 0 CHECK(development_only IN (0, 1));

ALTER TABLE players ADD COLUMN permission_only INTEGER NOT NULL DEFAULT 0 CHECK(permission_only IN (0, 1));
ALTER TABLE players ADD COLUMN manual_permission_level INTEGER CHECK(manual_permission_level BETWEEN 0 AND 4);
ALTER TABLE players ADD COLUMN observed_permission_level INTEGER CHECK(observed_permission_level BETWEEN 0 AND 4);
ALTER TABLE players ADD COLUMN observed_at INTEGER CHECK((observed_permission_level IS NULL) = (observed_at IS NULL));

CREATE TABLE advanced_queue (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    server_id INTEGER NOT NULL UNIQUE REFERENCES servers ON DELETE CASCADE,
    version_name TEXT
) STRICT;

CREATE TABLE advanced_checks (
    id INTEGER PRIMARY KEY,
    enrollment_id INTEGER NOT NULL REFERENCES advanced_queue ON DELETE CASCADE,
    checked_at INTEGER NOT NULL,
    protocol INTEGER,
    known_profile INTEGER NOT NULL CHECK(known_profile BETWEEN 0 AND 6),
    fresh_profile INTEGER NOT NULL CHECK(fresh_profile BETWEEN 0 AND 6),
    whitelist_evidence INTEGER NOT NULL CHECK(whitelist_evidence BETWEEN 0 AND 2)
) STRICT;

CREATE INDEX advanced_checks_enrollment ON advanced_checks(enrollment_id, id DESC);

CREATE TRIGGER advanced_checks_prune AFTER INSERT ON advanced_checks BEGIN
    DELETE FROM advanced_checks
    WHERE enrollment_id = new.enrollment_id AND id < (
        SELECT id FROM advanced_checks
        WHERE enrollment_id = new.enrollment_id ORDER BY id DESC LIMIT 1 OFFSET 19
    );
END;

CREATE TRIGGER advanced_address_changed AFTER UPDATE OF ip, port ON servers
WHEN (old.ip, old.port) IS NOT (new.ip, new.port) BEGIN
    UPDATE servers SET loader_evidence = NULL WHERE id = new.id;
    INSERT OR REPLACE INTO advanced_queue(server_id)
        SELECT server_id FROM advanced_queue WHERE server_id = new.id;
    UPDATE players SET observed_permission_level = NULL, observed_at = NULL
    WHERE server_id = new.id AND observed_at IS NOT NULL;
END;
