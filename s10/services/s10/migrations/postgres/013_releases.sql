-- Migration 013: which commit each release was built from.
--
-- A deploy records one row per version. File evidence reads it to name the
-- commit an error first appeared in, and to turn the paths in a stack into
-- paths in the repository.
CREATE TABLE IF NOT EXISTS releases (
    tenant_id   TEXT NOT NULL,
    service     TEXT NOT NULL,
    version     TEXT NOT NULL,
    repo        TEXT,
    commit_sha  TEXT NOT NULL,
    build_root  TEXT,
    path_prefix TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, service, version)
);
