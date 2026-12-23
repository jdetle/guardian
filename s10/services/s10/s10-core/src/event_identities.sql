-- Who did what, when: the only fields a retention report reads from an event.
-- Reading them from raw_envelopes means fetching every full JSON envelope.
-- Applied by PostgresRawStore::build_event_identities. Safe to run again.
CREATE TABLE IF NOT EXISTS event_identities (
    tenant_id   TEXT        NOT NULL,
    signal_id   TEXT        NOT NULL,
    ingested_at TIMESTAMPTZ NOT NULL,
    name        TEXT,
    uid         TEXT        NOT NULL,
    PRIMARY KEY (tenant_id, signal_id),
    FOREIGN KEY (tenant_id, signal_id)
        REFERENCES raw_envelopes (tenant_id, signal_id) ON DELETE CASCADE
);

-- Distinct and anonymous IDs are separate spaces, hence the prefixes.
CREATE OR REPLACE FUNCTION event_identity_uid(envelope JSONB) RETURNS TEXT
LANGUAGE sql IMMUTABLE AS $$
    SELECT coalesce('u:' || nullif(envelope->'identity'->>'distinct_id', ''),
                    'a:' || nullif(envelope->'identity'->>'anonymous_id', ''))
$$;

CREATE OR REPLACE FUNCTION record_event_identity() RETURNS TRIGGER
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO event_identities (tenant_id, signal_id, ingested_at, name, uid)
    SELECT NEW.tenant_id, NEW.signal_id, NEW.ingested_at, NEW.envelope->>'name', u.uid
    FROM (SELECT event_identity_uid(NEW.envelope) AS uid) u
    WHERE u.uid IS NOT NULL
    ON CONFLICT DO NOTHING;
    RETURN NULL;
END
$$;

-- A trigger covers every writer, whichever version of the ingest service runs.
CREATE OR REPLACE TRIGGER raw_envelopes_event_identity
    AFTER INSERT ON raw_envelopes
    FOR EACH ROW WHEN (NEW.kind = 'event')
    EXECUTE FUNCTION record_event_identity();
