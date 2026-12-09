-- Migration 007: indexes for the LLM cost rollup and trace-tree / correlation
-- lookups.

-- Partial index: only ai.usage events, keyed by tenant + time.
CREATE INDEX IF NOT EXISTS idx_re_ai_usage_tenant_ingested
    ON raw_envelopes (tenant_id, ingested_at)
    WHERE kind = 'event' AND envelope->>'name' = 'ai.usage';

-- Expression index on trace_id, partial on traced signals only.
CREATE INDEX IF NOT EXISTS idx_re_tenant_trace_ingested
    ON raw_envelopes (tenant_id, (envelope->'trace_context'->>'trace_id'), ingested_at)
    WHERE envelope->'trace_context'->>'trace_id' IS NOT NULL;
