-- Screenshots and other files in the conversation. A person uploads a file to a project
-- first; a message (or a new item) then names it. A message may only name a file its author
-- uploaded to that project, so a digest learned elsewhere opens nothing.

CREATE TABLE uploads (
    sha256     text NOT NULL,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    media_type text NOT NULL,
    bytes      bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (sha256, user_id, project_id)
);

CREATE TABLE message_files (
    message_id bigint NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    position   int NOT NULL,
    name       text NOT NULL,
    media_type text NOT NULL,
    sha256     text NOT NULL,
    bytes      bigint NOT NULL,
    PRIMARY KEY (message_id, position)
);

-- A message is text, files, or both.
ALTER TABLE messages DROP CONSTRAINT messages_body_check;
