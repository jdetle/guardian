-- Migration 010: alert rule states for s10-sentinel.
--
-- One row per rule: current ok|firing status, the last transition time, the
-- last evaluated value, and rule metadata denormalized at eval time so
-- /v1/alerts and the console need no knowledge of rules.yaml. The sentinel
-- (cron Container Apps Job) owns writes; s10-query reads.
CREATE TABLE IF NOT EXISTS alert_states (
    rule_id       TEXT PRIMARY KEY,
    tenant_id     TEXT NOT NULL DEFAULT '',
    status        TEXT NOT NULL CHECK (status IN ('ok', 'firing')),
    since         TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_value    DOUBLE PRECISION NOT NULL DEFAULT 0,
    last_eval     TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_notified TIMESTAMPTZ,
    title         TEXT NOT NULL DEFAULT '',
    severity      TEXT NOT NULL DEFAULT 'warning',
    runbook_url   TEXT NOT NULL DEFAULT '',
    threshold     DOUBLE PRECISION NOT NULL DEFAULT 0,
    comparison    TEXT NOT NULL DEFAULT 'gt'
);
