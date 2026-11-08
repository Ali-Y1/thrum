-- ADR-0034: related items are found by meaning as well as by words. One vector per item (its
-- title, body and latest passing spec, plan, close or triage summary), from the org's
-- embedding model. The vector has no fixed size, so the model can change without a migration;
-- search is exact within one org and space. pgvector is not a trusted extension: this needs
-- the database's superuser (the compose deployment's user is one).
CREATE EXTENSION IF NOT EXISTS vector;

CREATE TABLE item_embeddings (
    item_id      uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    org_id       uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    -- The model that made the vector; a vector of another model is never compared with it.
    model        text NOT NULL,
    -- md5 of the text embedded: a different text means the item is embedded again.
    content_md5  text NOT NULL,
    embedding    vector NOT NULL,
    embedded_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX item_embeddings_org_model ON item_embeddings (org_id, model);
