-- Containers (SDD §6.8, §6.9, §13, ADR-010): the inventory of each server, the user groups,
-- the global pause and the read models of the Containers tab. Metrics are never stored.

-- Write side: one inventory per server with a Docker access. `containers_json` holds every
-- `ObservedContainer` (state, health, restarts within the window, ports); never environment
-- variables.
CREATE TABLE container_inventories (
    server_id          TEXT PRIMARY KEY NOT NULL,
    reachability_json  TEXT NOT NULL,
    containers_json    TEXT NOT NULL,
    observed_at        TEXT,
    version            INTEGER NOT NULL
);

-- User groups of containers: stable rules (names, compose labels, globs), never Docker ids.
CREATE TABLE container_groups (
    id              TEXT PRIMARY KEY NOT NULL,
    name            TEXT NOT NULL,
    name_key        TEXT NOT NULL UNIQUE,
    color           TEXT NOT NULL,
    icon            TEXT,
    position        INTEGER NOT NULL,
    selectors_json  TEXT NOT NULL,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    version         INTEGER NOT NULL
);

-- The global pause ("Pausar la monitorización de contenedores"): a setting, one row.
CREATE TABLE container_settings (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    paused  INTEGER NOT NULL
);
INSERT INTO container_settings (id, paused) VALUES (1, 0);

-- Read side (`GetContainerMap`, the badge of the schematic and the side panel).
-- One row per server with a Docker access: its mode, transport and reachability.
CREATE TABLE rm_container_servers (
    server_id          TEXT PRIMARY KEY NOT NULL,
    monitoring         TEXT NOT NULL,            -- off | on_demand | always
    via                TEXT NOT NULL,            -- ssh | sftp | local
    reachability_json  TEXT NOT NULL,
    observed_at        TEXT,
    updated_at         TEXT NOT NULL
);

-- One row per known container (last known state).
CREATE TABLE rm_container_map (
    server_id       TEXT NOT NULL,
    container_id    TEXT NOT NULL,
    name            TEXT NOT NULL,
    project         TEXT,
    image           TEXT NOT NULL,
    state           TEXT NOT NULL,
    health          TEXT NOT NULL,
    data_json       TEXT NOT NULL,               -- the whole ObservedContainer
    last_changed_at TEXT NOT NULL,
    PRIMARY KEY (server_id, container_id)
);
CREATE INDEX rm_container_map_by_name ON rm_container_map (server_id, name);

-- Transitions of each container (by name: it survives recreations), for the side panel.
CREATE TABLE rm_container_history (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    server_id       TEXT NOT NULL,
    container_name  TEXT NOT NULL,
    ts              TEXT NOT NULL,
    level           TEXT NOT NULL,
    message         TEXT NOT NULL
);
CREATE INDEX rm_container_history_by_container ON rm_container_history (server_id, container_name, id);
