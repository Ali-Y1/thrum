-- ADR-0045: sessions that end when idle and that a person can see and end, a durable count of
-- failed sign-ins, second factors, and a record of what happened to an account.

ALTER TABLE sessions
    ADD COLUMN id           uuid NOT NULL DEFAULT gen_random_uuid(),
    ADD COLUMN last_seen_at timestamptz NOT NULL DEFAULT now(),
    ADD COLUMN ip           text,
    ADD COLUMN user_agent   text,
    -- When this session last proved a second factor; changing factors asks for a recent one.
    ADD COLUMN factor_at    timestamptz;
CREATE UNIQUE INDEX sessions_id ON sessions (id);
CREATE INDEX sessions_user ON sessions (user_id);

-- Sessions issued under the old thirty days get the new limit from now.
UPDATE sessions SET expires_at = least(expires_at, now() + interval '24 hours');

-- A login code no longer reaches staff or anyone with a password, and it now belongs to the org
-- that issued it; none in flight survives.
DELETE FROM login_codes;
ALTER TABLE login_codes ADD COLUMN org_id uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE;

-- Set by `thrum disable-user`: no sign-in of any kind, until `thrum enable-user`.
ALTER TABLE users ADD COLUMN disabled_at timestamptz;

CREATE TABLE login_throttle (
    -- `account:<hash of the address typed>`, known or not, `address:<ip>` or `factor:<user>`.
    key             text PRIMARY KEY,
    failures        integer NOT NULL DEFAULT 0,
    blocked_until   timestamptz,
    -- Stopped until `thrum unlock`: the standard's limit on consecutive failures.
    disabled        boolean NOT NULL DEFAULT false,
    last_failure_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE auth_events (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    kind       text NOT NULL CHECK (kind IN (
                   'signed_in', 'sign_in_failed', 'signed_out', 'password_changed',
                   'session_ended', 'sessions_ended', 'factor_failed',
                   'totp_enabled', 'totp_removed', 'passkey_added', 'passkey_removed',
                   'recovery_code_used', 'recovery_codes_renewed', 'membership_ended',
                   'password_reset', 'factors_reset', 'account_disabled', 'admin_revoked')),
    ip         text,
    user_agent text,
    at         timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX auth_events_user ON auth_events (user_id, at DESC);

-- The seed is sealed with THRUM_SECRETS_KEY (ADR-0023), the only secret here that must be read
-- back. Unconfirmed until a first code proves the person's app has it.
CREATE TABLE user_totp (
    user_id      uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    ciphertext   bytea NOT NULL,
    nonce        bytea NOT NULL,
    key_id       text NOT NULL,
    -- The last step a code was accepted for: a code works once.
    last_step    bigint NOT NULL DEFAULT 0,
    confirmed_at timestamptz,
    created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE recovery_codes (
    user_id   uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    code_hash text NOT NULL,
    used_at   timestamptz,
    PRIMARY KEY (user_id, code_hash)
);

CREATE TABLE passkeys (
    id            uuid PRIMARY KEY,
    user_id       uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name          text NOT NULL,
    credential_id text NOT NULL UNIQUE,
    -- Public key and counter; nothing here is secret.
    passkey       jsonb NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    last_used_at  timestamptz
);
CREATE INDEX passkeys_user ON passkeys (user_id);

-- One registration in flight per person.
CREATE TABLE passkey_registrations (
    user_id    uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    state      jsonb NOT NULL,
    expires_at timestamptz NOT NULL
);

-- What a correct password earns on an account with a second factor: five minutes to prove it.
CREATE TABLE mfa_tickets (
    ticket_hash   text PRIMARY KEY,
    user_id       uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    cookie        boolean NOT NULL,
    passkey_state jsonb,
    expires_at    timestamptz NOT NULL
);
