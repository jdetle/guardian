-- Migration 008: partial index over span envelopes by name + time.
--
-- Serves three readers: the /v1/llm/cost population scan (ai.generation
-- spans), the /v1/llm/generations listing, and /v1/metrics/aggregate
-- (http.server.request and friends).
CREATE INDEX IF NOT EXISTS idx_re_span_name_tenant_ingested
    ON raw_envelopes (tenant_id, (envelope->>'name'), ingested_at)
    WHERE kind = 'span';
