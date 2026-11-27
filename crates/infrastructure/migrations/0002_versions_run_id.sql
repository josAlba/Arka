-- `VersionDto.runId`: the run that produced each version (link from the registry to the
-- run detail). Back-filled from the write table.
ALTER TABLE rm_versions ADD COLUMN run_id TEXT;
UPDATE rm_versions SET run_id = (SELECT v.run_id FROM versions v WHERE v.id = rm_versions.id);
