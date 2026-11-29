-- Incremental deduplicated copies and bandwidth limits (ADR-013, SDD §13).
-- Old rows load with the defaults: zip versions, no limits.

-- The format of each version; `dedup_json` holds the `DedupStats` of a deduplicated one
-- (its logical size and new bytes are `original_size` and `stored_size`).
ALTER TABLE versions ADD COLUMN format TEXT NOT NULL DEFAULT 'zip'
    CHECK (format IN ('zip', 'dedup'));
ALTER TABLE versions ADD COLUMN dedup_json TEXT
    CHECK (dedup_json IS NULL OR json_valid(dedup_json));

-- The bandwidth limit of a destination and of a server (`NULL` = no limit). The general
-- one goes in `settings` (key `bandwidth`).
ALTER TABLE destinations ADD COLUMN bandwidth_json TEXT
    CHECK (bandwidth_json IS NULL OR json_valid(bandwidth_json));
ALTER TABLE servers ADD COLUMN bandwidth_json TEXT
    CHECK (bandwidth_json IS NULL OR json_valid(bandwidth_json));
