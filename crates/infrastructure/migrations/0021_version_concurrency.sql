-- Optimistic concurrency for the registry of copies (SDD §6.5, §13): every save of a
-- `BackupVersion` checks the version it was read at and stores `version + 1`, so a change
-- made meanwhile (a pin during the retention, a copy delivered by the synchronizer) is never
-- overwritten. Existing rows were saved once.
ALTER TABLE versions ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
