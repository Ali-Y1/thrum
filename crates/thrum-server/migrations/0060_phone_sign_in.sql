-- ADR-0092: a phone signs in by scanning a code that a signed-in browser shows, and holds a
-- session that refreshes: a short access token and a long refresh token, rotated on every use.

ALTER TABLE sessions DROP CONSTRAINT sessions_kind_check;
ALTER TABLE sessions ADD CONSTRAINT sessions_kind_check
    CHECK (kind IN ('sign_in', 'device', 'mcp', 'phone'));

ALTER TABLE sessions
    -- A phone session's refresh token in hand, hashed; only a phone session has one.
    ADD COLUMN refresh_hash      text UNIQUE,
    -- When the access token in hand (`token_hash`) stops being taken; null for other kinds.
    ADD COLUMN access_expires_at timestamptz,
    -- When the pair in hand was issued, and whether its access token was used since: together
    -- they tell a refresh retried after a lost answer from a stolen refresh token.
    ADD COLUMN refreshed_at      timestamptz,
    ADD COLUMN access_used       boolean NOT NULL DEFAULT false;

-- The refresh tokens a phone session rotated out. One presented again ends the session.
CREATE TABLE spent_refresh_tokens (
    refresh_hash text PRIMARY KEY,
    session_id   uuid NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    spent_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX spent_refresh_tokens_session ON spent_refresh_tokens (session_id);

-- What a signed-in person's browser shows a phone as a QR code. Holding the secret only lets a
-- phone ask to sign in; its person still approves the request with `Confirm`.
CREATE TABLE device_pairings (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    -- Only the QR code carries the secret; the board keeps its hash.
    secret_hash text NOT NULL UNIQUE,
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    -- When a phone asked with it: a pairing is used once.
    asked_at    timestamptz,
    -- What its person decided on the phone's request.
    decision    text CHECK (decision IN ('approved', 'denied'))
);
CREATE INDEX device_pairings_user ON device_pairings (user_id, expires_at);

-- The pairing a phone's grant came with: at most one grant per pairing, decided by the pairing's
-- person only, and turned into a phone session.
ALTER TABLE device_grants
    ADD COLUMN pairing_id uuid UNIQUE REFERENCES device_pairings (id) ON DELETE CASCADE;

-- A sign-in from the native app that asked for a phone session, by the name it gave.
ALTER TABLE mfa_tickets ADD COLUMN phone text;

ALTER TABLE auth_events DROP CONSTRAINT auth_events_kind_check;
ALTER TABLE auth_events ADD CONSTRAINT auth_events_kind_check CHECK (kind IN (
    'signed_in', 'sign_in_failed', 'signed_out', 'password_changed',
    'session_ended', 'sessions_ended', 'factor_failed',
    'totp_enabled', 'totp_removed', 'passkey_added', 'passkey_removed',
    'recovery_code_used', 'recovery_codes_renewed', 'membership_ended',
    'password_reset', 'factors_reset', 'account_disabled', 'admin_revoked',
    'device_approved', 'device_denied', 'mcp_approved', 'mcp_denied',
    'refresh_reused'));
