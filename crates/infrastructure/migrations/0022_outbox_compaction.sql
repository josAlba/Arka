-- Telemetry compaction of the outbox (SDD §9.4). `SpaceObserved`,
-- `ContainerInventoryObserved` and `DestinationSpeedMeasured` are frequent and only their
-- newest rows (or newest 40, for the speed samples) are needed to rebuild the read models.
-- This index makes both the per-type compaction and the `RetentionChanged` lookup of the
-- activity projector cheap without scanning the whole outbox.
CREATE INDEX outbox_by_type ON outbox (event_type, id);

-- The activity projector reads the `previous` retention of the first `RetentionChanged` of
-- a plan through `json_extract`; this partial index only covers those rows, so it stays
-- small and turns that lookup into a direct search by plan id.
CREATE INDEX outbox_retention_by_plan
    ON outbox (json_extract(payload_json, '$.plan_id'), id)
    WHERE event_type = 'RetentionChanged';
