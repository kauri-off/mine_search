CREATE TABLE icons(id INTEGER PRIMARY KEY, digest BLOB NOT NULL UNIQUE CHECK(length(digest)=32), favicon TEXT NOT NULL) STRICT;
CREATE TABLE servers(
 id INTEGER PRIMARY KEY AUTOINCREMENT, ip TEXT NOT NULL, port INTEGER NOT NULL,
 version_name TEXT NOT NULL, protocol INTEGER NOT NULL, description TEXT NOT NULL CHECK(json_valid(description)),
 is_online_mode INTEGER NOT NULL, is_checked INTEGER NOT NULL DEFAULT 0, is_crashed INTEGER NOT NULL DEFAULT 0,
 is_online INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
 disconnect_reason TEXT CHECK(disconnect_reason IS NULL OR json_valid(disconnect_reason)),
 requires_mods INTEGER NOT NULL, icon_id INTEGER REFERENCES icons(id), ping INTEGER, motd TEXT NOT NULL DEFAULT '',
 join_status TEXT NOT NULL DEFAULT 'undetermined' CHECK(join_status IN ('undetermined','spoofable','whitelist','password','modded','broken')),
 players_online INTEGER NOT NULL DEFAULT 0 CHECK(players_online>=0), players_max INTEGER NOT NULL DEFAULT 0 CHECK(players_max>=0),
 UNIQUE(ip,port)) STRICT;
CREATE TABLE players(id INTEGER PRIMARY KEY AUTOINCREMENT,server_id INTEGER NOT NULL REFERENCES servers ON DELETE CASCADE,
 name TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'none' CHECK(status IN ('none','regular','admin')),last_seen_at INTEGER NOT NULL,UNIQUE(server_id,name)) STRICT;
CREATE TABLE player_count_snapshots(server_id INTEGER NOT NULL REFERENCES servers ON DELETE CASCADE,players_online INTEGER NOT NULL CHECK(players_online>=0),
 players_max INTEGER NOT NULL CHECK(players_max>=0),recorded_at INTEGER NOT NULL,PRIMARY KEY(server_id,recorded_at)) STRICT, WITHOUT ROWID;
CREATE TABLE processed_results(result_id TEXT PRIMARY KEY,processed_at INTEGER NOT NULL) STRICT, WITHOUT ROWID;
CREATE TABLE worker_desired_settings(worker_id BLOB PRIMARY KEY,desired_name BLOB,desired_config BLOB,CHECK(desired_name IS NOT NULL OR desired_config IS NOT NULL)) STRICT, WITHOUT ROWID;

CREATE INDEX servers_updated ON servers(updated_at DESC,id DESC);
CREATE INDEX servers_online ON servers(players_online DESC,id DESC);
CREATE INDEX servers_ping ON servers((ping IS NULL),ping,id DESC);
CREATE INDEX results_time ON processed_results(processed_at);
CREATE VIRTUAL TABLE server_search USING fts5(ip,version_name,motd,content='servers',content_rowid='id',tokenize='trigram');
INSERT INTO server_search(server_search) VALUES('rebuild');
CREATE TRIGGER server_search_insert AFTER INSERT ON servers BEGIN
  INSERT INTO server_search(rowid,ip,version_name,motd) VALUES(new.id,new.ip,new.version_name,new.motd);
END;
CREATE TRIGGER server_search_delete AFTER DELETE ON servers BEGIN
  INSERT INTO server_search(server_search,rowid,ip,version_name,motd) VALUES('delete',old.id,old.ip,old.version_name,old.motd);
END;
CREATE TRIGGER server_search_update AFTER UPDATE OF id,ip,version_name,motd ON servers
WHEN (old.id,old.ip,old.version_name,old.motd) IS NOT (new.id,new.ip,new.version_name,new.motd) BEGIN
  INSERT INTO server_search(server_search,rowid,ip,version_name,motd) VALUES('delete',old.id,old.ip,old.version_name,old.motd);
  INSERT INTO server_search(rowid,ip,version_name,motd) VALUES(new.id,new.ip,new.version_name,new.motd);
END;
CREATE INDEX servers_icon_id ON servers(icon_id) WHERE icon_id IS NOT NULL;
CREATE INDEX players_server_seen ON players(server_id, last_seen_at DESC);
CREATE VIRTUAL TABLE player_search USING fts5(name,content='players',content_rowid='id',tokenize='trigram');
CREATE TRIGGER player_search_insert AFTER INSERT ON players BEGIN
  INSERT INTO player_search(rowid,name) VALUES(new.id,new.name);
END;
CREATE TRIGGER player_search_delete AFTER DELETE ON players BEGIN
  INSERT INTO player_search(player_search,rowid,name) VALUES('delete',old.id,old.name);
END;
CREATE TRIGGER player_search_update AFTER UPDATE OF id,name ON players
WHEN (old.id,old.name) IS NOT (new.id,new.name) BEGIN
  INSERT INTO player_search(player_search,rowid,name) VALUES('delete',old.id,old.name);
  INSERT INTO player_search(rowid,name) VALUES(new.id,new.name);
END;
