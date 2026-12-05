-- Keyset pagination of the activity log by the timestamp shown in the UI (seconds) and id.
-- The reader compares and orders by `substr(ts, 1, 19)` so rows that share a second still
-- have a stable order and the cursor never skips or repeats one.
CREATE INDEX activity_by_second_and_id ON activity (substr(ts, 1, 19), id);
