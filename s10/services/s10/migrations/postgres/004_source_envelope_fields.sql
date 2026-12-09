-- Source-attribution columns on raw_envelopes.
-- First-party SDK traffic defaults to source='own', received_via='sdk';
-- forwarded vendor signals carry their origin and (source, source_event_id) dedup key.

ALTER TABLE raw_envelopes
    ADD COLUMN IF NOT EXISTS source          TEXT NOT NULL DEFAULT 'own',
    ADD COLUMN IF NOT EXISTS source_event_id TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS received_via    TEXT NOT NULL DEFAULT 'sdk';

-- Cross-source dedup: collapse (source, source_event_id) duplicates from
-- tee + batch-export overlap. Partial index — only forwarded rows carry an id.
CREATE UNIQUE INDEX IF NOT EXISTS uq_re_source_event
    ON raw_envelopes (tenant_id, source, source_event_id)
    WHERE source_event_id <> '';
