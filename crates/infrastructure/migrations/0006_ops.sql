-- Periodic verification (SDD §9.3, §10.8, RF-22): versions of each plan found corrupt or missing by the periodic
-- verification. The schematic shows a warning on the line while there is any.
ALTER TABLE rm_resources ADD COLUMN damaged_versions INTEGER NOT NULL DEFAULT 0;
UPDATE rm_resources SET damaged_versions = (
    SELECT COUNT(*) FROM versions v
    WHERE v.plan_id = rm_resources.plan_id AND v.status IN ('corrupt', 'missing')
);
