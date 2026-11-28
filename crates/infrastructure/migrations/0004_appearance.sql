-- Appearance of servers and server groups (SDD §6.10.1, §6.13, §13).
--
-- * `color` (NULL = inherit: server → group → app accent): a tone of the identity palette
--   (`identity-1` … `identity-12`) or a free hue already shifted out of the reserved zones
--   (`hue:NNN`). See `IdentityColor`.
-- * `icon` (NULL = the default icon of its kind): `lib:<key>` (closed list, `ICON_KEYS`) or
--   `img:<image id>`.
-- * `images`: icons uploaded by the user, normalised to a square PNG of 256 × 256 without
--   metadata and deduplicated by SHA-256. An image nobody uses is deleted when it is removed.
--
-- The 8 tones of the former group palette (`group-1` … `group-8`) move to the nearest tone of
-- the identity palette. Events already in the outbox keep their `group-N` colours: the event
-- codec maps them the same way (`legacy_group_color`).

CREATE TABLE images (
    id          TEXT PRIMARY KEY NOT NULL,
    sha256      TEXT NOT NULL UNIQUE,
    mime        TEXT NOT NULL,                -- always image/png
    width       INTEGER NOT NULL,
    height      INTEGER NOT NULL,
    bytes       BLOB NOT NULL,
    created_at  TEXT NOT NULL
);
CREATE INDEX images_by_created_at ON images (created_at);

-- --- Servers ----------------------------------------------------------------------------------
ALTER TABLE servers ADD COLUMN color TEXT;
ALTER TABLE servers ADD COLUMN icon TEXT;

-- --- Server groups: `color` becomes nullable and moves to the identity palette ---------------
ALTER TABLE server_groups ADD COLUMN identity_color TEXT;
UPDATE server_groups SET identity_color = CASE color
    WHEN 'group-1' THEN 'identity-8'    -- índigo
    WHEN 'group-2' THEN 'identity-9'    -- violeta
    WHEN 'group-3' THEN 'identity-11'   -- fucsia
    WHEN 'group-4' THEN 'identity-12'   -- rosa
    WHEN 'group-5' THEN 'identity-6'    -- celeste
    WHEN 'group-6' THEN 'identity-5'    -- cian
    WHEN 'group-7' THEN 'identity-1'    -- arena → lima (the ambers are reserved)
    WHEN 'group-8' THEN 'identity-7'    -- pizarra → azul
    ELSE NULL
END;
ALTER TABLE server_groups DROP COLUMN color;
ALTER TABLE server_groups RENAME COLUMN identity_color TO color;
ALTER TABLE server_groups ADD COLUMN icon TEXT;

-- --- Read side --------------------------------------------------------------------------------
-- `group_color` is the colour of the server's group, denormalised by the projection so the
-- queries resolve the inheritance without joins.
ALTER TABLE rm_servers ADD COLUMN color TEXT;
ALTER TABLE rm_servers ADD COLUMN icon TEXT;
ALTER TABLE rm_servers ADD COLUMN group_color TEXT;

ALTER TABLE rm_server_groups DROP COLUMN color;
ALTER TABLE rm_server_groups ADD COLUMN color TEXT;
ALTER TABLE rm_server_groups ADD COLUMN icon TEXT;
UPDATE rm_server_groups SET color = (SELECT g.color FROM server_groups g WHERE g.id = rm_server_groups.id);
UPDATE rm_servers SET group_color = (SELECT g.color FROM server_groups g WHERE g.id = rm_servers.group_id);
