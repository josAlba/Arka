-- A copy decoded and re-encoded by a transfer (another key, or in clear) keeps the SHA-256
-- of its file as stored, so its content cannot be compared with the source copy's. This flag
-- records that the clear content was checked against the SHA-256 of the version (SDD §6.11.2,
-- §16.1): `is_transferred` demands it before releasing the copy of the source. Existing
-- copies were recorded by the code that checked them.
ALTER TABLE version_copies ADD COLUMN content_verified INTEGER NOT NULL DEFAULT 0;
