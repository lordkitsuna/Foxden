-- ADR 0061: plugins, separate processes that register themselves.
CREATE TABLE plugins (
    id              uuid PRIMARY KEY,
    name            text NOT NULL,
    -- As .NET's System.Version writes it: 2 to 4 numbers.
    version         text NOT NULL,
    description     text NOT NULL DEFAULT '',
    overview        text NOT NULL DEFAULT '',
    owner           text NOT NULL DEFAULT '',
    category        text NOT NULL DEFAULT '',
    changelog       text NOT NULL DEFAULT '',
    -- The settings schema (foxden_core::SettingsSchema), an array.
    settings_schema jsonb NOT NULL DEFAULT '[]',
    -- The values set, an object (checked against the schema when read).
    configuration   jsonb NOT NULL DEFAULT '{}',
    image           bytea,
    image_type      text,
    enabled         boolean NOT NULL DEFAULT true,
    registered_at   timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
