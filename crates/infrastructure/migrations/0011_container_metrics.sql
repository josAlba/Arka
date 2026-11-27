-- 3-docker · aggregated history of the container metrics (SDD §10.5, ADR-010 phase 3).
--
-- Only aggregates: 1-minute points kept 24 h and 1-hour points kept 30 days, by container
-- NAME (it survives recreations). Never raw samples, environment variables or logs.
-- `resolution`: 'm' (minute) or 'h' (hour); `bucket` = start of the minute or hour (Unix s).
CREATE TABLE container_metrics (
    server_id       TEXT    NOT NULL,
    container_name  TEXT    NOT NULL,
    resolution      TEXT    NOT NULL CHECK (resolution IN ('m', 'h')),
    bucket          INTEGER NOT NULL,
    samples         INTEGER NOT NULL,
    cpu_avg         REAL    NOT NULL,
    cpu_max         REAL    NOT NULL,
    mem_avg         REAL    NOT NULL,
    mem_max         REAL    NOT NULL,
    mem_limit       INTEGER,
    net_rx          REAL    NOT NULL,
    net_tx          REAL    NOT NULL,
    block_read      REAL    NOT NULL,
    block_write     REAL    NOT NULL,
    PRIMARY KEY (server_id, container_name, resolution, bucket)
) WITHOUT ROWID;
CREATE INDEX container_metrics_by_age ON container_metrics (resolution, bucket);
