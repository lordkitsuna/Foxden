-- ADR 0063: external sign-in providers and the identities linked to users.
CREATE TABLE sign_in_providers (
    id         uuid PRIMARY KEY,
    -- 'Ldap' or 'Oidc'.
    kind       text NOT NULL CHECK (kind IN ('Ldap', 'Oidc')),
    name       text NOT NULL,
    enabled    boolean NOT NULL DEFAULT false,
    -- The kind's settings (foxden-core SignInSettings), without the secret.
    settings   jsonb NOT NULL,
    -- LDAP: the search account's password; OIDC: the client secret.
    -- Write-only through the API.
    secret     text,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- A provider's permanent id for a person (LDAP entryUUID/objectGUID,
-- OIDC issuer and subject), linked to one user.
CREATE TABLE user_identities (
    provider_id uuid NOT NULL REFERENCES sign_in_providers ON DELETE CASCADE,
    subject     text NOT NULL,
    user_id     uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    linked_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (provider_id, subject),
    UNIQUE (provider_id, user_id)
);
CREATE INDEX user_identities_user ON user_identities (user_id);
