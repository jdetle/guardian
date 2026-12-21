CREATE INDEX CONCURRENTLY IF NOT EXISTS idx_re_recent
ON raw_envelopes (ingested_at DESC, tenant_id DESC, signal_id DESC) INCLUDE (kind);
CREATE INDEX CONCURRENTLY IF NOT EXISTS idx_re_tenant_recent
ON raw_envelopes (tenant_id, ingested_at DESC, signal_id DESC) INCLUDE (kind);
