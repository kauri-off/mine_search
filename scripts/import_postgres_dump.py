import argparse
import gzip
import hashlib
import os
import re
import sqlite3
import tempfile
from contextlib import closing
from datetime import datetime, timedelta, timezone
from pathlib import Path

MIGRATION = (
    Path(__file__).resolve().parents[1]
    / "backend/migrations/2026-12-02-000000-0000_sqlite_catalog"
)
COPY = re.compile(rb"COPY public\.([a-z_]+) \(([a-z_, ]+)\) FROM stdin;\n")
SETVAL = re.compile(
    rb"SELECT pg_catalog\.setval\('public\.(servers|players)_id_seq', "
    rb"(\d+), (true|false)\);\n"
)
ESCAPE = re.compile(rb"\\(x[0-9a-fA-F]{1,2}|[0-7]{1,3}|.)")
TEXT_ESCAPES = {
    b"b": b"\b", b"f": b"\f", b"n": b"\n", b"r": b"\r",
    b"t": b"\t", b"v": b"\v",
}
EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)
MICROSECOND = timedelta(microseconds=1)
COLUMNS = {
    "servers": set(
        "id ip port version_name protocol description is_online_mode "
        "is_checked is_crashed is_online created_at updated_at disconnect_reason "
        "requires_mods favicon ping motd join_status".split()
    ),
    "players": {"id", "server_id", "name", "status", "last_seen_at"},
    "player_count_snapshots": {"server_id", "players_online", "players_max", "recorded_at"},
    "processed_results": {"result_id", "processed_at"},
    "worker_desired_settings": {"worker_id", "desired_name", "desired_config"},
    "__diesel_schema_migrations": {"version", "run_on"},
}
CURRENT_COUNTS = {"players_online", "players_max"}
REQUIRED = {"servers", "players", "player_count_snapshots", "processed_results"}
INT_COLUMNS = CURRENT_COUNTS | {"id", "port", "protocol", "server_id", "ping"}
BLOB_COLUMNS = COLUMNS["worker_desired_settings"]


def unescape(match):
    token = match[1]
    if token[:1] == b"x" and len(token) > 1:
        return bytes([int(token[1:], 16)])
    if b"0" <= token[:1] <= b"7":
        return bytes([int(token, 8) & 255])
    return TEXT_ESCAPES.get(token, token)


def value(column, raw):
    if raw == rb"\N":
        return None
    if column in INT_COLUMNS:
        number = int(raw)
        return max(0, number) if column in CURRENT_COUNTS else number
    if column.startswith("is_") or column == "requires_mods":
        return {b"t": 1, b"f": 0}[raw]
    if column.endswith("_at"):
        timestamp = datetime.fromisoformat(raw.decode("ascii"))
        if timestamp.tzinfo is None:
            raise ValueError(f"{column} is missing a time zone")
        return (timestamp - EPOCH) // MICROSECOND

    decoded = ESCAPE.sub(unescape, raw) if b"\\" in raw else raw
    if column in BLOB_COLUMNS:
        if not decoded.startswith(rb"\x"):
            raise ValueError(f"{column} must use PostgreSQL hex bytea format")
        return bytes.fromhex(decoded[2:].decode("ascii"))
    return decoded.decode("utf-8")


def columns_supported(table, columns):
    required = COLUMNS.get(table)
    actual = set(columns)
    return (
        required is not None
        and len(actual) == len(columns)
        and (actual == required or (table == "servers" and actual == required | CURRENT_COUNTS))
    )


def copy_rows(conn, source, table, columns):
    if not columns_supported(table, columns):
        raise ValueError(f"unsupported COPY columns for {table}")

    target = list(columns)
    is_servers = table == "servers"
    legacy_servers = is_servers and "players_online" not in columns
    if is_servers:
        favicon_column = columns.index("favicon")
        motd_column = columns.index("motd")
        target[favicon_column] = "icon_id"

    placeholders = ", ".join("?" for _ in columns)
    insert = f"INSERT INTO {table} ({', '.join(target)}) VALUES ({placeholders})"
    batch = []
    count = 0
    for line in source:
        if line == b"\\.\n":
            break
        count += 1
        if table == "__diesel_schema_migrations":
            continue
        try:
            fields = line.removesuffix(b"\n").split(b"\t")
            values = [value(name, raw) for name, raw in zip(columns, fields, strict=True)]
        except (ValueError, KeyError) as error:
            raise ValueError(f"invalid COPY row {count} in {table}") from error
        if is_servers:
            favicon = values[favicon_column]
            if favicon is not None:
                digest = hashlib.sha256(favicon.encode("utf-8")).digest()
                conn.execute(
                    "INSERT INTO icons (digest, favicon) VALUES (?, ?) "
                    "ON CONFLICT(digest) DO NOTHING",
                    (digest, favicon),
                )
                icon_id, existing = conn.execute(
                    "SELECT id, favicon FROM icons WHERE digest = ?", (digest,)
                ).fetchone()
                if existing != favicon:
                    raise ValueError("favicon SHA-256 collision")
                values[favicon_column] = icon_id
            if legacy_servers:
                values[motd_column] = re.sub(r"§.", "", values[motd_column], flags=re.DOTALL)
        batch.append(values)
        if len(batch) == 4096:
            conn.executemany(insert, batch)
            batch.clear()
    else:
        raise ValueError(f"unterminated COPY block in {table}")
    if batch:
        conn.executemany(insert, batch)
    return count, legacy_servers


def load_dump(conn, source):
    counts = {}
    sequences = {}
    legacy_servers = False
    for line in source:
        if match := SETVAL.fullmatch(line):
            table, current, called = match.groups()
            sequences[table.decode("ascii")] = int(current) - (called == b"false")
        if not line.startswith(b"COPY "):
            continue
        match = COPY.fullmatch(line)
        if match is None:
            raise ValueError("expected a plain SQL dump using pg_dump text COPY")
        table = match[1].decode("ascii")
        if table in counts:
            raise ValueError(f"duplicate COPY block for {table}")
        columns = match[2].decode("ascii").split(", ")
        count, legacy = copy_rows(conn, source, table, columns)
        counts[table] = count
        legacy_servers |= legacy

    if missing := REQUIRED.difference(counts):
        raise ValueError(f"missing COPY tables: {', '.join(sorted(missing))}")
    if sequences.keys() != {"players", "servers"}:
        raise ValueError("missing PostgreSQL sequence positions for players or servers")
    for table, last in sequences.items():
        updated = conn.execute(
            "UPDATE sqlite_sequence SET seq = max(seq, ?) WHERE name = ?", (last, table)
        )
        if updated.rowcount == 0:
            conn.execute("INSERT INTO sqlite_sequence (name, seq) VALUES (?, ?)", (table, last))

    if legacy_servers:
        conn.execute(
            """
            UPDATE servers
            SET (players_online, players_max) = (
                SELECT players_online, players_max
                FROM player_count_snapshots
                WHERE server_id = servers.id
                ORDER BY recorded_at DESC LIMIT 1
            )
            WHERE EXISTS (
                SELECT 1 FROM player_count_snapshots WHERE server_id = servers.id
            )
            """
        )
    counts.pop("__diesel_schema_migrations", None)
    for table, expected in counts.items():
        (actual,) = conn.execute(f"SELECT count(*) FROM {table}").fetchone()
        if actual != expected:
            raise ValueError(f"row count mismatch in {table}")
    return counts


def import_dump(dump, output):
    if os.path.lexists(output):
        raise FileExistsError(f"output already exists: {output}")
    with tempfile.TemporaryDirectory(prefix=".minesearch-import-", dir=output.parent) as temp:
        staged = Path(temp) / "catalog.sqlite3"
        staged.touch(mode=0o600)
        open_dump = gzip.open if dump.suffix == ".gz" else open
        with closing(sqlite3.connect(staged)) as conn:
            conn.execute("PRAGMA foreign_keys = ON")
            conn.executescript((MIGRATION / "up.sql").read_text(encoding="utf-8"))
            with conn, open_dump(dump, "rb") as source:
                conn.execute("BEGIN")
                conn.execute("PRAGMA defer_foreign_keys = ON")
                lines = (
                    line.removesuffix(b"\r\n") + b"\n" if line.endswith(b"\r\n") else line
                    for line in source
                )
                counts = load_dump(conn, lines)
                conn.execute(
                    """
                    CREATE TABLE __diesel_schema_migrations (
                        version VARCHAR(50) PRIMARY KEY NOT NULL,
                        run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
                    )
                    """
                )
                version = MIGRATION.name.split("_", 1)[0].replace("-", "")
                conn.execute("INSERT INTO __diesel_schema_migrations (version) VALUES (?)", (version,))
                conn.execute("ANALYZE")

            if conn.execute("PRAGMA foreign_key_check").fetchone() is not None:
                raise ValueError("SQLite foreign key check failed")
            check = conn.execute("PRAGMA integrity_check").fetchall()
            if check != [("ok",)]:
                raise ValueError("SQLite integrity check failed")
            for (table,) in conn.execute(
                "SELECT name FROM sqlite_schema WHERE name IN ('server_search', 'player_search')"
            ).fetchall():
                conn.execute(f"INSERT INTO {table} ({table}, rank) VALUES ('integrity-check', 1)")
            conn.commit()
        os.link(staged, output)
    return counts


def main():
    parser = argparse.ArgumentParser(description="Convert a MineSearch PostgreSQL dump to SQLite")
    parser.add_argument("dump", type=Path, help="pg_dump SQL file, optionally gzip compressed")
    parser.add_argument("output", type=Path, help="path for the new SQLite database")
    args = parser.parse_args()
    try:
        counts = import_dump(args.dump, args.output)
    except (OSError, EOFError, ValueError, sqlite3.Error) as error:
        parser.exit(1, f"Import failed: {error}\n")
    for table, count in sorted(counts.items()):
        print(f"{table}: {count}")
    print(f"SQLite database created at {args.output}")


if __name__ == "__main__":
    main()
