-- The schematic stops loading the server and plan aggregates per request (issue #56):
-- the transit lock, the destinations and the removable source volume of each resource are
-- kept in `rm_resources`. The projector recomputes them from the write tables and a rebuild
-- replays the outbox, so the columns are idempotent.

ALTER TABLE rm_resources ADD COLUMN transit_json TEXT
    CHECK (transit_json IS NULL OR json_valid(transit_json));
ALTER TABLE rm_resources ADD COLUMN targets_json TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(targets_json));
ALTER TABLE rm_resources ADD COLUMN source_volume_json TEXT
    CHECK (source_volume_json IS NULL OR json_valid(source_volume_json));

-- Existing rows: the destinations and the removable volume are straight from the plan.
UPDATE rm_resources SET targets_json = COALESCE(
    (SELECT p.targets_json FROM plans p WHERE p.id = rm_resources.plan_id), '[]');

UPDATE rm_resources SET source_volume_json = (
    SELECT json_object(
        'uuid', json_extract(p.source_json, '$.volume.uuid'),
        'label', json_extract(p.source_json, '$.volume.label'),
        'whenConnected', CASE WHEN json_extract(p.schedule_json, '$.kind') = 'when_connected'
                              THEN json('true') ELSE json('false') END)
    FROM plans p
    WHERE p.id = rm_resources.plan_id
      AND json_extract(p.source_json, '$.volume.uuid') IS NOT NULL);

-- Existing rows: the transit lock of the access the plan uses (the same rules as
-- `Access::transit` / `Access::transit_security`, SDD §14.3).
UPDATE rm_resources SET transit_json = (
    SELECT CASE
        WHEN json_extract(a.value, '$.kind') IN ('mysql', 'postgres', 'mongo') THEN json_object(
            'encrypted', CASE
                WHEN json_extract(a.value, '$.tunnel') IS NOT NULL THEN json('true')
                WHEN json_extract(a.value, '$.tls') = 'disabled' THEN json('false')
                WHEN json_extract(a.value, '$.tls') = 'verify_identity' THEN json('true')
                WHEN json_extract(a.value, '$.tls') IN ('preferred', 'required')
                     AND json_extract(a.value, '$.certificate') IS NOT NULL THEN json('true')
                WHEN json_extract(a.value, '$.tls') = 'required' THEN json('true')
                ELSE json('false') END,
            'security', CASE
                WHEN json_extract(a.value, '$.tunnel') IS NOT NULL THEN 'verified'
                WHEN json_extract(a.value, '$.tls') = 'disabled' THEN 'open'
                WHEN json_extract(a.value, '$.tls') = 'verify_identity' THEN 'verified'
                WHEN json_extract(a.value, '$.tls') IN ('preferred', 'required')
                     AND json_extract(a.value, '$.certificate') IS NOT NULL THEN 'verified'
                WHEN json_extract(a.value, '$.tls') = 'required' THEN 'unverified'
                ELSE 'open' END,
            'channel', CASE
                WHEN json_extract(a.value, '$.tunnel') IS NOT NULL THEN 'sshTunnel'
                WHEN json_extract(a.value, '$.tls') = 'disabled' THEN 'plainDatabase'
                WHEN json_extract(a.value, '$.tls') = 'preferred' THEN 'tlsIfOffered'
                ELSE 'tls' END)
        WHEN json_extract(a.value, '$.kind') = 'sftp' THEN
            json_object('encrypted', json('true'), 'security', 'verified', 'channel', 'ssh')
        WHEN json_extract(a.value, '$.kind') = 'ftp' THEN json_object(
            'encrypted', CASE WHEN json_extract(a.value, '$.security') = 'plain' THEN json('false') ELSE json('true') END,
            'security', CASE WHEN json_extract(a.value, '$.security') = 'plain'
                             THEN 'open' ELSE 'verified' END,
            'channel', CASE WHEN json_extract(a.value, '$.security') = 'plain'
                            THEN 'plainFtp' ELSE 'ftps' END)
        WHEN json_extract(a.value, '$.kind') = 'local' THEN NULL
        WHEN json_extract(a.value, '$.kind') = 'docker' THEN CASE
            WHEN json_extract(a.value, '$.transport.via') = 'local' THEN NULL
            ELSE json_object('encrypted', json('true'), 'security', 'verified', 'channel', 'ssh') END
        WHEN json_extract(a.value, '$.kind') = 'redis' THEN json_object(
            'encrypted', CASE WHEN json_extract(a.value, '$.copy.via') = 'ssh' THEN json('true') ELSE json('false') END,
            'security', CASE WHEN json_extract(a.value, '$.copy.via') = 'ssh'
                             THEN 'verified' ELSE 'open' END,
            'channel', CASE WHEN json_extract(a.value, '$.copy.via') = 'ssh'
                            THEN 'ssh' ELSE 'plainDatabase' END)
        ELSE NULL
    END
    FROM json_each((SELECT s.accesses_json FROM servers s
                    WHERE s.id = rm_resources.server_id)) a
    WHERE json_extract(a.value, '$.kind') = rm_resources.access
    LIMIT 1);

-- The maximum space and `GetDedupRepository` filter the versions by destination and format
-- in one query.
CREATE INDEX IF NOT EXISTS versions_by_format_status ON versions (format, status);
CREATE INDEX IF NOT EXISTS rm_destinations_by_position ON rm_destinations (position);
