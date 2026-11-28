-- Space watch and alerts (SDD §10.9, §10.10, §13): the space watch of the servers, of this computer and
-- of the destinations, and the notification centre.

-- Write side: one watch per subject. `paths_json` keeps the last level and measure of each
-- path (the hysteresis needs them); the measures shown live in `rm_space`.
CREATE TABLE space_watch (
    subject_kind  TEXT NOT NULL,                -- server | thisMac | destination
    subject_id    TEXT NOT NULL,                -- uuid, or `this-mac`
    enabled       INTEGER NOT NULL,
    policy_json   TEXT,                         -- override of the global thresholds
    paths_json    TEXT NOT NULL,
    observed_at   TEXT,
    version       INTEGER NOT NULL,
    PRIMARY KEY (subject_kind, subject_id)
);

-- Write side: the alerts of the centre. Open ones are never deleted; resolved ones are kept
-- 90 days ("Limpiar resueltas" deletes them before).
CREATE TABLE alerts (
    id            TEXT PRIMARY KEY NOT NULL,
    kind          TEXT NOT NULL,
    severity      TEXT NOT NULL,                -- info | warning | critical
    subject_kind  TEXT NOT NULL,
    subject_id    TEXT NOT NULL,                -- grouping key within its kind
    subject_json  TEXT NOT NULL,
    title_key     TEXT NOT NULL,
    params_json   TEXT NOT NULL,
    first_at      TEXT NOT NULL,
    last_at       TEXT NOT NULL,
    count         INTEGER NOT NULL,
    state         TEXT NOT NULL,                -- open | resolved
    resolved_at   TEXT,
    resolved_by   TEXT,                         -- auto | manual
    read_at       TEXT,
    version       INTEGER NOT NULL
);
-- One open alert per kind and subject (repetitions are grouped).
CREATE UNIQUE INDEX alerts_open_subject ON alerts (kind, subject_kind, subject_id)
    WHERE state = 'open';
CREATE INDEX alerts_resolved_at ON alerts (resolved_at) WHERE state = 'resolved';

-- Read models.
-- The last measure of every path (no history).
CREATE TABLE rm_space (
    subject_kind    TEXT NOT NULL,
    subject_id      TEXT NOT NULL,
    path            TEXT NOT NULL,
    position        INTEGER NOT NULL,           -- order of the paths of a subject
    total           INTEGER,                    -- NULL: not reported (FTP AVBL)
    free            INTEGER,
    level           TEXT NOT NULL,              -- unknown | ok | low | critical
    next_copy_fits  INTEGER NOT NULL,
    shortfall_json  TEXT,
    reason          TEXT,                       -- why it could not be measured
    reason_message  TEXT,
    measured_at     TEXT,
    observed_at     TEXT NOT NULL,
    PRIMARY KEY (subject_kind, subject_id, path)
);

-- Open alerts and those resolved in the last 90 days.
CREATE TABLE rm_alerts (
    id              TEXT PRIMARY KEY NOT NULL,
    kind            TEXT NOT NULL,
    severity        TEXT NOT NULL,
    subject_kind    TEXT NOT NULL,
    subject_id      TEXT NOT NULL,
    server_id       TEXT,
    plan_id         TEXT,
    destination_id  TEXT,
    params_json     TEXT NOT NULL,
    search_text     TEXT NOT NULL,              -- lowercase names and reason
    first_at        TEXT NOT NULL,
    last_at         TEXT NOT NULL,
    count           INTEGER NOT NULL,
    state           TEXT NOT NULL,
    resolved_at     TEXT,
    resolved_by     TEXT,
    read_at         TEXT
);
CREATE INDEX rm_alerts_last_at ON rm_alerts (last_at DESC, id DESC);
CREATE INDEX rm_alerts_state ON rm_alerts (state);
