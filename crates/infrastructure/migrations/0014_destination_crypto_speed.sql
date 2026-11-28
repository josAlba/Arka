-- Destination encryption and speed (SDD §6.11.1, §16.1, §13). `destinations.encryption_json` already
-- exists (0010): it now keeps the public keys of a destination that encrypts.

-- Read side: the speed and reliability of each destination, projected from the storage
-- events (`DestinationSpeedMeasured`, connections, deliveries). JSON lists, trimmed by the
-- projector: the last measured transfers, the connection changes and the deliveries of the
-- last 30 days.
CREATE TABLE rm_destination_stats (
    destination_id  TEXT PRIMARY KEY NOT NULL,
    samples_json    TEXT NOT NULL DEFAULT '[]',
    changes_json    TEXT NOT NULL DEFAULT '[]',
    deliveries_json TEXT NOT NULL DEFAULT '[]',
    updated_at      TEXT NOT NULL
);
