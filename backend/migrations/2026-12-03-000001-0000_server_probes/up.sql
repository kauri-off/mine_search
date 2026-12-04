ALTER TABLE servers ADD COLUMN address_revision INTEGER NOT NULL DEFAULT 0;

CREATE TABLE server_probe_checks (
    id INTEGER PRIMARY KEY,
    server_id INTEGER NOT NULL REFERENCES servers ON DELETE CASCADE,
    started_at INTEGER NOT NULL,
    checked_at INTEGER NOT NULL,
    version_name TEXT,
    protocol INTEGER,
    known_profile INTEGER NOT NULL CHECK(known_profile BETWEEN 0 AND 6),
    fresh_profile INTEGER NOT NULL CHECK(fresh_profile BETWEEN 0 AND 6),
    whitelist_evidence INTEGER NOT NULL CHECK(whitelist_evidence BETWEEN 0 AND 2),
    vanilla_entry INTEGER GENERATED ALWAYS AS (
        CASE
            WHEN 1 IN (known_profile, fresh_profile) THEN 1
            WHEN 3 IN (known_profile, fresh_profile) THEN 3
            WHEN 4 IN (known_profile, fresh_profile) THEN 4
            WHEN known_profile = 2 AND fresh_profile = 2 THEN 2
            WHEN 6 IN (known_profile, fresh_profile) THEN 6
            WHEN 5 IN (known_profile, fresh_profile) THEN 5
            ELSE 0
        END
    ) VIRTUAL NOT NULL,
    entry_strength INTEGER GENERATED ALWAYS AS (
        CASE
            WHEN fresh_profile = 1 OR (known_profile BETWEEN 1 AND 3 AND fresh_profile BETWEEN 1 AND 3) THEN 3
            WHEN known_profile = 1 THEN 2
            WHEN known_profile BETWEEN 2 AND 4 OR fresh_profile BETWEEN 2 AND 4 THEN 1
            ELSE 0
        END
    ) VIRTUAL NOT NULL
) STRICT;

CREATE INDEX server_probe_checks_recent ON server_probe_checks(server_id, started_at DESC, id DESC);

CREATE TABLE server_probe_profiles (
    server_id INTEGER NOT NULL REFERENCES servers ON DELETE CASCADE,
    name TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    observed_at INTEGER NOT NULL,
    permission_level INTEGER CHECK(permission_level BETWEEN 0 AND 4),
    PRIMARY KEY (server_id, name)
) STRICT, WITHOUT ROWID;

INSERT INTO server_probe_checks
    (id, server_id, started_at, checked_at, version_name, protocol, known_profile, fresh_profile, whitelist_evidence)
SELECT c.id, q.server_id, c.checked_at, c.checked_at,
       CASE WHEN c.id = (SELECT max(last.id) FROM advanced_checks last WHERE last.enrollment_id = q.id)
            THEN q.version_name END,
       c.protocol, c.known_profile, c.fresh_profile, c.whitelist_evidence
FROM advanced_checks c JOIN advanced_queue q ON c.enrollment_id = q.id;

INSERT INTO server_probe_profiles (server_id, name, started_at, observed_at, permission_level)
SELECT server_id, name, observed_at, observed_at, observed_permission_level
FROM players
WHERE name IN ('MineSearchKnown', 'MineSearchFresh') AND observed_permission_level BETWEEN 0 AND 4;

UPDATE servers
SET version_name = coalesce(nullif(version_name, ''), (
        SELECT version_name FROM advanced_queue WHERE server_id = servers.id
    ), ''),
    protocol = CASE WHEN protocol = 0 THEN coalesce((
        SELECT protocol FROM server_probe_checks WHERE server_id = servers.id AND protocol IS NOT NULL
        ORDER BY started_at DESC, id DESC LIMIT 1
    ), 0) ELSE protocol END
WHERE development_only;

DROP TRIGGER advanced_address_changed;
DROP TRIGGER advanced_checks_prune;
DROP TABLE advanced_checks;
DROP TABLE advanced_queue;
DELETE FROM players WHERE permission_only;
ALTER TABLE players DROP COLUMN observed_at;
ALTER TABLE players DROP COLUMN observed_permission_level;
ALTER TABLE players DROP COLUMN manual_permission_level;
ALTER TABLE players DROP COLUMN permission_only;
ALTER TABLE servers DROP COLUMN development_only;

CREATE TRIGGER server_probe_checks_prune AFTER INSERT ON server_probe_checks BEGIN
    DELETE FROM server_probe_checks
    WHERE server_id = new.server_id
      AND id NOT IN (
          SELECT id FROM server_probe_checks WHERE server_id = new.server_id
          ORDER BY started_at DESC, id DESC LIMIT 20
      )
      AND id != (
          SELECT id FROM server_probe_checks WHERE server_id = new.server_id
          ORDER BY entry_strength DESC, started_at DESC, id DESC LIMIT 1
      );
END;

CREATE TRIGGER server_probe_address_changed AFTER UPDATE OF ip, port ON servers
WHEN (old.ip, old.port) IS NOT (new.ip, new.port) BEGIN
    UPDATE servers SET address_revision = old.address_revision + 1, loader_evidence = NULL WHERE id = new.id;
    DELETE FROM server_probe_checks WHERE server_id = new.id;
    DELETE FROM server_probe_profiles WHERE server_id = new.id;
END;
