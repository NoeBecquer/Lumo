CREATE TABLE IF NOT EXISTS settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS rooms (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    mode TEXT NOT NULL,
    name TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS devices (
    mode TEXT NOT NULL,
    mac TEXT NOT NULL,
    endpoint TEXT NOT NULL,
    name TEXT,
    room_id INTEGER REFERENCES rooms (id) ON DELETE SET NULL,
    PRIMARY KEY (mode, mac)
);

CREATE INDEX IF NOT EXISTS devices_by_room ON devices (mode, room_id);
