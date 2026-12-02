import gzip
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

from import_postgres_dump import import_dump

DUMP = """COPY public.player_count_snapshots (server_id, players_online, players_max, recorded_at) FROM stdin;
1\t-1\t40\t2026-08-13 12:00:00.123456+03
1\t12\t50\t2026-08-13 12:01:00+03
2\t-3\t40\t2026-08-13 12:00:00+03
\\.
COPY public.players (id, server_id, name, status, last_seen_at) FROM stdin;
3\t2\tA\\tB\\\\C\tadmin\t2026-08-13 09:00:00+00
\\.
COPY public.processed_results (result_id, processed_at) FROM stdin;
test-result\t2026-08-13 09:00:00+00
\\.
COPY public.servers (id, ip, port, version_name, protocol, description, is_online_mode, is_checked, is_crashed, is_online, created_at, updated_at, disconnect_reason, requires_mods, favicon, ping, motd, join_status) FROM stdin;
1\t192.0.2.1\t25565\tVersion\t1\t{"text":"Описание"}\tt\tf\tf\tt\t2026-08-13 09:00:00+00\t2026-08-13 09:00:00+00\t\\N\tf\tdata:image/png;base64,abc\t20\t§aСервер\tundetermined
2\t192.0.2.1\t25566\tVersion\t1\t{}\tf\tf\tf\tt\t2026-08-13 09:00:00+00\t2026-08-13 09:00:00+00\t\\N\tf\tdata:image/png;base64,abc\t\\N\tOther\twhitelist
\\.
COPY public.worker_desired_settings (worker_id, desired_name, desired_config) FROM stdin;
\\\\x776f726b6572\t\\\\x00ffff\t\\N
\\.
SELECT pg_catalog.setval('public.players_id_seq', 99, true);
SELECT pg_catalog.setval('public.servers_id_seq', 140, true);
"""


class DumpImportTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name)

    def test_imports_related_rows_from_gzip(self):
        dump = self.directory / "fixture.sql.gz"
        with gzip.open(dump, "wb") as file:
            file.write(DUMP.replace("\n", "\r\n").encode())
        output = self.directory / "out.sqlite3"

        self.assertEqual(import_dump(dump, output), {
            "player_count_snapshots": 3,
            "players": 1,
            "processed_results": 1,
            "servers": 2,
            "worker_desired_settings": 1,
        })
        with closing(sqlite3.connect(output)) as db:
            rows = db.execute(
                "SELECT id, port, motd, players_online, icon_id FROM servers ORDER BY id"
            ).fetchall()
            self.assertEqual(rows, [(1, 25565, "Сервер", 12, 1), (2, 25566, "Other", 0, 1)])
            self.assertEqual(db.execute("SELECT COUNT(*) FROM icons").fetchone(), (1,))
            self.assertEqual(
                db.execute("SELECT name, last_seen_at FROM players").fetchone(),
                ("A\tB\\C", 1786611600000000),
            )
            self.assertEqual(
                db.execute("SELECT recorded_at FROM player_count_snapshots ORDER BY recorded_at LIMIT 1 OFFSET 1").fetchone(),
                (1786611600123456,),
            )
            self.assertEqual(dict(db.execute("SELECT name, seq FROM sqlite_sequence")), {
                "players": 99,
                "servers": 140,
            })
            self.assertEqual(
                db.execute("SELECT * FROM worker_desired_settings").fetchone(),
                (b"worker", b"\x00\xff\xff", None),
            )
            self.assertEqual(
                db.execute("SELECT rowid FROM server_search WHERE server_search MATCH 'сервер'").fetchall(),
                [(1,)],
            )
        with self.assertRaises(FileExistsError):
            import_dump(dump, output)

    def test_rejects_orphan_row_and_does_not_publish(self):
        dump = self.directory / "fixture.sql"
        dump.write_text(DUMP.replace("3\t2\tA", "3\t999\tA"), encoding="utf-8")
        output = self.directory / "out.sqlite3"
        with self.assertRaises(sqlite3.IntegrityError):
            import_dump(dump, output)
        self.assertFalse(output.exists())
