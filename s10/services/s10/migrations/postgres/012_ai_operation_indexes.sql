CREATE INDEX IF NOT EXISTS idx_re_tenant_ai_operation
    ON raw_envelopes (tenant_id, (envelope->'attributes'->>'ai.operation_id'), ingested_at)
    WHERE kind = 'span';

CREATE INDEX IF NOT EXISTS idx_re_tenant_ai_provider_request
    ON raw_envelopes (tenant_id, (envelope->'attributes'->>'ai.provider_request_id'), ingested_at)
    WHERE kind = 'span';
