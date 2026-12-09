CREATE TABLE IF NOT EXISTS raw_envelopes (
    tenant_id   TEXT        NOT NULL,
    ingested_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    signal_id   TEXT        NOT NULL,
    kind        TEXT        NOT NULL,
    envelope    JSONB       NOT NULL,
    PRIMARY KEY (tenant_id, signal_id)
);

CREATE INDEX IF NOT EXISTS idx_re_tenant_kind_ingested
    ON raw_envelopes (tenant_id, kind, ingested_at DESC);
