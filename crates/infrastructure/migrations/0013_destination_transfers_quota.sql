-- Destination transfers and quotas (SDD §6.11.2, §6.11.3, §13). 0012 is reserved.

-- The maximum space Arka may use in a destination (`NULL` = none) and whether the copies
-- were over it at the last observation.
ALTER TABLE destinations ADD COLUMN quota_json TEXT;
ALTER TABLE destinations ADD COLUMN quota_exceeded INTEGER NOT NULL DEFAULT 0;

-- Write side: the transfers between destinations (one job per row; resumable).
CREATE TABLE destination_transfers (
    id              TEXT PRIMARY KEY NOT NULL,
    from_id         TEXT NOT NULL,
    to_id           TEXT NOT NULL,
    from_name       TEXT NOT NULL,
    to_name         TEXT NOT NULL,
    mode            TEXT NOT NULL,              -- move | copy
    scope_json      TEXT NOT NULL,              -- null (every plan) or ["<plan id>", ...]
    retarget_plans  INTEGER NOT NULL,
    remove_source   INTEGER NOT NULL,
    state           TEXT NOT NULL,              -- queued | copying | retargeting | cleaning | succeeded | failed | cancelled
    resumable       INTEGER NOT NULL DEFAULT 0, -- failed: "Reanudar" continues it
    reason          TEXT,
    progress_json   TEXT NOT NULL,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    finished_at     TEXT,
    version         INTEGER NOT NULL
);
CREATE INDEX destination_transfers_by_state ON destination_transfers (state, created_at);
