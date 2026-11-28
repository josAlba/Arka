-- Personal schematic layout (SDD §14.3 "Disposición personal", RF-62; §13): interface preferences the UI
-- keeps in the app database instead of the browser storage. One JSON object per key (the
-- layout of the schematic, one per mode: `schematic.layout.convergent` and
-- `schematic.layout.radial`). Arka does not interpret them; SQLite checks they are JSON.
CREATE TABLE ui_prefs (
    key        TEXT PRIMARY KEY NOT NULL,
    value_json TEXT NOT NULL CHECK (json_valid(value_json)),
    updated_at TEXT NOT NULL
);
