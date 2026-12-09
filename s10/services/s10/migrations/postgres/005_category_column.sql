-- Migration 005: index on envelope category for GroupBy::Category queries
CREATE INDEX IF NOT EXISTS idx_re_tenant_category_ingested
    ON raw_envelopes (tenant_id, (envelope->>'category'), ingested_at DESC)
    WHERE envelope->>'category' IS NOT NULL;
