-- ADR-0044: a person's chat limits are staff's to set, member by member, over the chat file's
-- defaults. NULL: the chat file's default (`limits.max_messages_per_chat`,
-- `limits.max_usd_micros_per_chat`, `limits.daily_usd_micros_per_user`); 0: no limit.
CREATE TABLE chat_member_limits (
    org_id                  uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    user_id                 uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    max_messages_per_chat   int CHECK (max_messages_per_chat >= 0),
    max_usd_micros_per_chat bigint CHECK (max_usd_micros_per_chat >= 0),
    daily_usd_micros        bigint CHECK (daily_usd_micros >= 0),
    updated_by              uuid REFERENCES users (id) ON DELETE SET NULL,
    updated_at              timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, user_id)
);
