-- Migration 006: expression index on event name for breakdown/funnel/retention.
-- Partial on kind='event' since the analytics endpoints scan events by name
-- within a tenant + time window.
CREATE INDEX IF NOT EXISTS idx_re_tenant_name_ingested
    ON raw_envelopes (tenant_id, (envelope->>'name'), ingested_at)
    WHERE kind = 'event';
