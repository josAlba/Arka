-- The encrypted copies stored before 0025 were written by a run or by the synchronizer from a
-- file whose SHA-256 had just been checked: they count as proof when a transfer decides
-- whether a version is already in its new destination (SDD §6.11.2). Without this, a transfer
-- would take every one of them for an unproven file and store it again.
UPDATE version_copies SET content_verified = 1 WHERE state = 'available' AND key_id IS NOT NULL;
