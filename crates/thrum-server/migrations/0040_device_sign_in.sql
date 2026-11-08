-- ADR-0048: a terminal signs in through a grant a person approves in a browser, and holds a
-- device session: weeks instead of hours, and narrower than its person.

ALTER TABLE sessions
    ADD COLUMN kind text NOT NULL DEFAULT 'sign_in' CHECK (kind IN ('sign_in', 'device')),
    -- What the terminal called itself, `thrumctl on laptop`; only a device session has one.
    ADD COLUMN name text;

CREATE TABLE device_grants (
    -- Only the terminal holds the device code; the board keeps its hash.
    device_code_hash text PRIMARY KEY,
    -- What the person compares with their terminal: eight letters, no vowels.
    user_code        text NOT NULL UNIQUE,
    name             text NOT NULL,
    ip               text,
    user_agent       text,
    created_at       timestamptz NOT NULL DEFAULT now(),
    expires_at       timestamptz NOT NULL,
    -- Who approved or denied it, and when; a grant is decided once.
    user_id          uuid REFERENCES users (id) ON DELETE CASCADE,
    approved_at      timestamptz,
    denied_at        timestamptz,
    -- Polling faster than the interval answers `slow_down`.
    polled_at        timestamptz
);
CREATE INDEX device_grants_ip ON device_grants (ip, expires_at);

ALTER TABLE auth_events DROP CONSTRAINT auth_events_kind_check;
ALTER TABLE auth_events ADD CONSTRAINT auth_events_kind_check CHECK (kind IN (
    'signed_in', 'sign_in_failed', 'signed_out', 'password_changed',
    'session_ended', 'sessions_ended', 'factor_failed',
    'totp_enabled', 'totp_removed', 'passkey_added', 'passkey_removed',
    'recovery_code_used', 'recovery_codes_renewed', 'membership_ended',
    'password_reset', 'factors_reset', 'account_disabled', 'admin_revoked',
    'device_approved', 'device_denied'));
