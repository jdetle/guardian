-- Migration 011: notification cursors for s10-sentinel.
--
-- One row per notification channel (e.g. `sms-bugs:rust-blog`). cursor_ms is
-- the ingest time up to which the channel has already notified, so each cron
-- run only reports issues that appeared since the previous successful send.
-- The sentinel owns writes; nothing else reads it.
CREATE TABLE IF NOT EXISTS notify_cursors (
    channel    TEXT PRIMARY KEY,
    cursor_ms  BIGINT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
