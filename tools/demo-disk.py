import os
import pathlib
import sqlite3
import struct
import sys
import tempfile

target = pathlib.Path(sys.argv[1])
target.parent.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(dir=target.parent) as work:
    work = pathlib.Path(work)
    database = work / "demo.db"
    connection = sqlite3.connect(database)
    connection.executescript("""
        CREATE TABLE demo(id INTEGER PRIMARY KEY, name TEXT, value INTEGER);
        INSERT INTO demo VALUES (1, 'alpha', 10), (2, 'beta', 20), (3, 'gamma', 30);
    """)
    connection.close()
    image = database.read_bytes()

    disk = work / "nvme.img"
    with disk.open("wb") as output:
        output.write(b"sqlitekernel:scratch")
        # Match DB_HEADER and DB_DATA in sqlite-vfs/src/files.rs.
        output.seek(8192)
        output.write(struct.pack("<8sQ", b"SQLDBv1\0", len(image)))
        output.seek(12288)
        output.write(image)
        output.truncate(16 * 1024 * 1024)
    try:
        os.link(disk, target)
    except FileExistsError:
        pass  # A persistent image may already contain user data.
