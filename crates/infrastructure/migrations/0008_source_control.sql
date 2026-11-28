-- SourceControl (SDD §6.14, §13): the Git repositories Arka knows on each server and what
-- each access can do. The state of a repository (branch, changes, commits) is read live and
-- never stored; the mirrors of the read-only mode live in the cache folder, not here.

-- Write side: one row per repository (`GitRepository`). Removing the server forgets them.
CREATE TABLE git_repositories (
    id           TEXT PRIMARY KEY NOT NULL,
    server_id    TEXT NOT NULL REFERENCES servers(id) ON DELETE CASCADE,
    access       TEXT NOT NULL,                -- sftp | local | ftp
    path         TEXT NOT NULL,                -- top of the working tree (absolute)
    mode         TEXT NOT NULL,                -- commands | read_only
    detected_at  TEXT NOT NULL,
    pinned       INTEGER NOT NULL,             -- added by hand: a detection never forgets it
    version      INTEGER NOT NULL,
    UNIQUE (server_id, path)
);

-- The capability probe of an access (`git --version` through exec). Overwritten by the next
-- probe; never secrets.
CREATE TABLE git_capabilities (
    server_id    TEXT NOT NULL REFERENCES servers(id) ON DELETE CASCADE,
    access       TEXT NOT NULL,
    can_exec     INTEGER NOT NULL,
    git_version  TEXT,
    checked_at   TEXT NOT NULL,
    PRIMARY KEY (server_id, access)
);
