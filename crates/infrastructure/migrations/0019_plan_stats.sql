-- Charts (SDD §9.3, §13, §14.3, §17). Read side only: both tables are refreshed
-- from the write tables when an event names a run or a version, and rebuilt from the outbox.

-- One row per finished run (succeeded, failed or cancelled): `GetPlanStats`.
CREATE TABLE rm_plan_stats (
    run_id          TEXT PRIMARY KEY NOT NULL,
    plan_id         TEXT NOT NULL,
    server_id       TEXT NOT NULL,
    finished_at     TEXT NOT NULL,
    outcome         TEXT NOT NULL,              -- succeeded | failed | cancelled
    trigger         TEXT NOT NULL,              -- manual | scheduled | retry
    duration_ms     INTEGER NOT NULL,
    phases_json     TEXT NOT NULL DEFAULT '[]', -- [[phase, ms], …] in pipeline order
    version_id      TEXT,
    original_bytes  INTEGER,
    stored_bytes    INTEGER,
    warnings        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX rm_plan_stats_by_plan ON rm_plan_stats (plan_id, finished_at);

-- One row per (destination, version) that was stored there: `GetStorageGrowth` (the daily
-- size of a destination, its forecast and the sunburst of what each task keeps).
CREATE TABLE rm_storage_history (
    destination_id  TEXT NOT NULL,
    version_id      TEXT NOT NULL,
    plan_id         TEXT NOT NULL,
    server_id       TEXT NOT NULL,
    bytes           INTEGER NOT NULL,
    stored_at       TEXT NOT NULL,
    deleted_at      TEXT,
    PRIMARY KEY (destination_id, version_id)
);
CREATE INDEX rm_storage_history_by_destination ON rm_storage_history (destination_id, stored_at);
