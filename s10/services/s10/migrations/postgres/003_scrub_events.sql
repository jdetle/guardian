CREATE TABLE IF NOT EXISTS raw_envelopes_scrub_events (
    tenant_id   TEXT        NOT NULL,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    signal_id   TEXT        NOT NULL,
    kind        TEXT        NOT NULL,
    rule_label  TEXT        NOT NULL,
    hits        INT         NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_rse_tenant_occurred
    ON raw_envelopes_scrub_events (tenant_id, occurred_at DESC);
