-- Server groups (SDD §6.10, §13): a named, coloured and ordered set of servers. Membership
-- lives in `servers.group_id` (NULL = "Sin grupo").

CREATE TABLE server_groups (
    id          TEXT PRIMARY KEY NOT NULL,
    name        TEXT NOT NULL,
    -- `lower(name)` computed in Rust (Unicode aware): names are unique ignoring case.
    name_key    TEXT NOT NULL UNIQUE,
    color       TEXT NOT NULL,               -- group-1 … group-8 (`GroupColor::as_str`)
    position    INTEGER NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    version     INTEGER NOT NULL
);
CREATE INDEX server_groups_by_position ON server_groups (position);

-- The handler moves the servers of a deleted group to "Sin grupo" in the same transaction;
-- the foreign key guards against a group deleted with members.
ALTER TABLE servers ADD COLUMN group_id TEXT REFERENCES server_groups (id);
CREATE INDEX servers_by_group ON servers (group_id) WHERE group_id IS NOT NULL;

-- Read side: the group of each server and the groups themselves (counts, state and space are
-- aggregated by the query handlers from `rm_servers` + `rm_resources`).
ALTER TABLE rm_servers ADD COLUMN group_id TEXT;
CREATE INDEX rm_servers_by_group ON rm_servers (group_id);

CREATE TABLE rm_server_groups (
    id          TEXT PRIMARY KEY NOT NULL,
    name        TEXT NOT NULL,
    color       TEXT NOT NULL,
    position    INTEGER NOT NULL,
    updated_at  TEXT NOT NULL
);
CREATE INDEX rm_server_groups_by_position ON rm_server_groups (position, id);
