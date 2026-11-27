-- Restores (SDD §6.12, §10.7, §13): restore jobs and their history.

-- Write side: one row per job. The items (target, state, phases, result) live in
-- `items_json`; a job is only mutated by its pipeline and by `CancelRestore` (last write wins).
CREATE TABLE restores (
    id                TEXT PRIMARY KEY NOT NULL,
    state             TEXT NOT NULL,             -- queued | running | succeeded | partially_succeeded | failed | cancelled
    active            INTEGER NOT NULL,          -- 1 while queued or running
    cancel_requested  INTEGER NOT NULL,
    point_in_time     TEXT,
    safety_json       TEXT NOT NULL,             -- {on, runs, versions}
    items_json        TEXT NOT NULL,
    created_at        TEXT NOT NULL,
    started_at        TEXT,
    finished_at       TEXT
);
CREATE INDEX restores_active ON restores (created_at) WHERE active = 1;

-- Read side: the history of the Restore screen (`ListRestores`), projected from the
-- `Restore*` events. `summary_json` is the row the UI shows.
CREATE TABLE rm_restores (
    id            TEXT PRIMARY KEY NOT NULL,
    created_at    TEXT NOT NULL,
    state         TEXT NOT NULL,
    summary_json  TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
CREATE INDEX rm_restores_by_date ON rm_restores (created_at, id);

-- Servers written by each restore (filter of the history by server).
CREATE TABLE rm_restore_servers (
    restore_id  TEXT NOT NULL,
    server_id   TEXT NOT NULL,
    PRIMARY KEY (restore_id, server_id)
);
CREATE INDEX rm_restore_servers_by_server ON rm_restore_servers (server_id, restore_id);
