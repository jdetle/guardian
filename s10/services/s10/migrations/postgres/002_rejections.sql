CREATE TABLE IF NOT EXISTS raw_envelopes_rejections (
    tenant_id       TEXT        NOT NULL,
    kind            TEXT        NOT NULL,
    name            TEXT        NOT NULL,
    reason          TEXT        NOT NULL,
    signal_id       TEXT        NOT NULL,
    distinct_combos BIGINT      NOT NULL,
    attribute_keys  TEXT        NOT NULL,
    rejected_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_rer_tenant_rejected
    ON raw_envelopes_rejections (tenant_id, rejected_at DESC);
