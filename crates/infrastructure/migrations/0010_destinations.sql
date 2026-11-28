-- Destinations (SDD §6.3, §6.5, §6.11, §13, ADR-011): destinations, the destinations of each plan
-- and the copies of each version. Existing data keeps working: the default destination
-- "Este Mac" (fixed id) is the primary of every plan and holds every version.

-- Write side: the destinations (no secrets: only `SecretRef`s and public keys).
CREATE TABLE destinations (
    id              TEXT PRIMARY KEY NOT NULL,
    name            TEXT NOT NULL,
    name_key        TEXT NOT NULL,
    kind            TEXT NOT NULL,              -- thisMac | externalDisk | usbStick | ...
    location_json   TEXT NOT NULL,
    encryption_json TEXT,                       -- SDD §16.1 (public data only)
    status_json     TEXT NOT NULL,
    enabled         INTEGER NOT NULL,
    removed         INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    version         INTEGER NOT NULL
);
CREATE UNIQUE INDEX destinations_live_name ON destinations (name_key) WHERE removed = 0;

INSERT INTO destinations (id, name, name_key, kind, location_json, encryption_json,
                          status_json, enabled, removed, created_at, updated_at, version)
VALUES ('00000000-0000-7000-8000-000000000001', 'Este Mac', 'este mac', 'thisMac',
        '{"type":"this_mac"}', NULL, '{"state":"unknown"}', 1, 0,
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 1);

-- The destinations of a plan, the primary first (an empty list = Este Mac only).
ALTER TABLE plans ADD COLUMN targets_json TEXT NOT NULL DEFAULT '[]';

-- Write side: one copy per version and destination.
CREATE TABLE version_copies (
    version_id       TEXT NOT NULL,
    destination_id   TEXT NOT NULL,
    role             TEXT NOT NULL,             -- primary | copy
    state            TEXT NOT NULL,             -- pending | available | missing | corrupt | failed | deleted
    key_id           TEXT,
    stored_size      INTEGER,
    sha256           TEXT,
    stored_at        TEXT,
    pending_since    TEXT,
    last_verified_at TEXT,
    deleted_reason   TEXT,
    deleted_at       TEXT,
    error_code       TEXT,
    error_message    TEXT,
    PRIMARY KEY (version_id, destination_id)
);
CREATE INDEX version_copies_by_destination ON version_copies (destination_id, state);

-- Every existing version lives in Este Mac, with the state of the version.
INSERT INTO version_copies (version_id, destination_id, role, state, stored_size, sha256,
                            stored_at, last_verified_at, deleted_reason, deleted_at)
SELECT id, '00000000-0000-7000-8000-000000000001', 'primary', status, stored_size, sha256,
       created_at, last_verified_at, deleted_reason, deleted_at
FROM versions;

-- Read models.
-- The copies of each version, denormalised for the registry (SDD §8.1).
ALTER TABLE rm_versions ADD COLUMN copies_json TEXT NOT NULL DEFAULT '[]';
UPDATE rm_versions SET copies_json = (
    SELECT json_group_array(json_object(
        'destination', c.destination_id, 'role', c.role, 'state', c.state,
        'storedSize', c.stored_size, 'storedAt', c.stored_at,
        'pendingSince', c.pending_since, 'message', c.error_message))
    FROM version_copies c WHERE c.version_id = rm_versions.id
);

-- The destinations with the counts of their copies (Destinos screen, fourth column).
CREATE TABLE rm_destinations (
    id               TEXT PRIMARY KEY NOT NULL,
    position         INTEGER NOT NULL,
    versions         INTEGER NOT NULL,
    used_bytes       INTEGER NOT NULL,
    pending          INTEGER NOT NULL,
    failed           INTEGER NOT NULL,
    last_delivery_at TEXT,
    plans            INTEGER NOT NULL,
    primary_of       INTEGER NOT NULL,
    updated_at       TEXT NOT NULL
);
