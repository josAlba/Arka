-- Restore drills (SDD §10.11, RF-50; §13). `drills` is the history of the drills
-- that ended (passed, failed or skipped; never deleted), `drill_journal` the drills in
-- progress (the start-up purge cleans what a crash left: their staging folder and their
-- test database), `drill_plan_settings` the cadence and test server of the tasks that have
-- their own (the global settings live in `settings`, key `drill`), and `rm_drills` the
-- read model the Registro, the resource panel and the report read.
CREATE TABLE drills (
    id                 TEXT PRIMARY KEY NOT NULL,
    version_id         TEXT NOT NULL,
    plan_id            TEXT NOT NULL,
    server_id          TEXT NOT NULL,
    version_created_at TEXT NOT NULL,
    trigger            TEXT NOT NULL CHECK (trigger IN ('scheduled', 'manual')),
    method             TEXT NOT NULL,
    outcome            TEXT NOT NULL CHECK (outcome IN ('passed', 'failed', 'skipped')),
    detail             TEXT,
    checked            INTEGER NOT NULL,
    total              INTEGER NOT NULL,
    reduced            INTEGER NOT NULL DEFAULT 0,
    findings_json      TEXT NOT NULL CHECK (json_valid(findings_json)),
    started_at         TEXT NOT NULL,
    finished_at        TEXT NOT NULL
);
CREATE INDEX drills_by_plan ON drills (plan_id, finished_at);

CREATE TABLE drill_journal (
    drill_id   TEXT PRIMARY KEY NOT NULL,
    version_id TEXT NOT NULL,
    -- `{ "server": …, "access": "mysql", "database": "arka_drill_…" }` or NULL.
    test_json  TEXT CHECK (test_json IS NULL OR json_valid(test_json)),
    started_at TEXT NOT NULL
);

CREATE TABLE drill_plan_settings (
    plan_id        TEXT PRIMARY KEY NOT NULL,
    cadence        TEXT NOT NULL CHECK (cadence IN ('inherit', 'off', 'every')),
    every_days     INTEGER,
    test_mode      TEXT NOT NULL CHECK (test_mode IN ('inherit', 'none', 'server')),
    test_server_id TEXT,
    updated_at     TEXT NOT NULL
);

CREATE TABLE rm_drills (
    id                 TEXT PRIMARY KEY NOT NULL,
    version_id         TEXT NOT NULL,
    plan_id            TEXT NOT NULL,
    server_id          TEXT NOT NULL,
    plan_name          TEXT NOT NULL,
    server_name        TEXT NOT NULL,
    version_created_at TEXT NOT NULL,
    trigger            TEXT NOT NULL,
    method             TEXT NOT NULL,
    outcome            TEXT NOT NULL,
    reason             TEXT,
    checked            INTEGER NOT NULL,
    total              INTEGER NOT NULL,
    reduced            INTEGER NOT NULL DEFAULT 0,
    findings_json      TEXT NOT NULL,
    started_at         TEXT NOT NULL,
    finished_at        TEXT NOT NULL,
    duration_ms        INTEGER NOT NULL
);
CREATE INDEX rm_drills_by_version ON rm_drills (version_id, finished_at);
CREATE INDEX rm_drills_by_plan ON rm_drills (plan_id, finished_at);
CREATE INDEX rm_drills_by_finished ON rm_drills (finished_at);
