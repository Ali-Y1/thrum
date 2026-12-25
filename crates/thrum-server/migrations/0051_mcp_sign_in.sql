-- An MCP client (Claude Code, claude.ai) signs in by OAuth 2.1: it registers itself, its person
-- approves it in the app, and it gets an `mcp` session that only the board's MCP endpoint takes.

ALTER TABLE sessions DROP CONSTRAINT sessions_kind_check;
ALTER TABLE sessions ADD CONSTRAINT sessions_kind_check
    CHECK (kind IN ('sign_in', 'device', 'mcp'));

-- A client as it registered itself (RFC 7591): public, so no secret; its name is its own word.
CREATE TABLE oauth_apps (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name          text NOT NULL,
    redirect_uris text[] NOT NULL,
    ip            text,
    created_at    timestamptz NOT NULL DEFAULT now(),
    -- When a person last let it in; one never let in is swept after a day.
    used_at       timestamptz
);
CREATE INDEX oauth_apps_ip ON oauth_apps (ip, created_at);

-- A client asking for a person's session: the app shows it by its id, which is no secret.
CREATE TABLE oauth_requests (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    app_id         uuid NOT NULL REFERENCES oauth_apps (id) ON DELETE CASCADE,
    redirect_uri   text NOT NULL,
    state          text,
    -- PKCE (RFC 7636), S256 only: the client proves it is the one that asked.
    code_challenge text NOT NULL,
    ip             text,
    user_agent     text,
    created_at     timestamptz NOT NULL DEFAULT now(),
    expires_at     timestamptz NOT NULL,
    -- Who approved it, and when, and the hash of the code the client exchanges; a denied
    -- request is deleted.
    user_id        uuid REFERENCES users (id) ON DELETE CASCADE,
    approved_at    timestamptz,
    code_hash      text UNIQUE
);
CREATE INDEX oauth_requests_ip ON oauth_requests (ip, expires_at);

ALTER TABLE auth_events DROP CONSTRAINT auth_events_kind_check;
ALTER TABLE auth_events ADD CONSTRAINT auth_events_kind_check CHECK (kind IN (
    'signed_in', 'sign_in_failed', 'signed_out', 'password_changed',
    'session_ended', 'sessions_ended', 'factor_failed',
    'totp_enabled', 'totp_removed', 'passkey_added', 'passkey_removed',
    'recovery_code_used', 'recovery_codes_renewed', 'membership_ended',
    'password_reset', 'factors_reset', 'account_disabled', 'admin_revoked',
    'device_approved', 'device_denied', 'mcp_approved', 'mcp_denied'));
