-- Migration 009: Sentry-style issue grouping.
--
-- issue_states carries the human verdict per (tenant, fingerprint):
-- open (default when absent) | resolved | ignored.
CREATE TABLE IF NOT EXISTS issue_states (
    tenant_id   TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    status      TEXT NOT NULL CHECK (status IN ('open', 'resolved', 'ignored')),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, fingerprint)
);

CREATE INDEX IF NOT EXISTS idx_re_bug_group_tenant_ingested
    ON raw_envelopes (
        tenant_id,
        (coalesce(envelope->'bug'->>'fingerprint',
                  envelope->'attributes'->>'fingerprint',
                  envelope->>'name')),
        ingested_at
    )
    WHERE kind = 'bug';
