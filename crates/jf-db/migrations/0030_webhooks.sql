-- ADR 0061: outgoing webhooks, signed POSTs of server events.
CREATE TABLE webhooks (
    id          uuid PRIMARY KEY,
    name        text NOT NULL,
    url         text NOT NULL,
    -- The HMAC-SHA256 key deliveries are signed with.
    secret      text NOT NULL,
    -- The event types delivered; empty for all.
    event_types text[] NOT NULL DEFAULT '{}',
    enabled     boolean NOT NULL DEFAULT true,
    created_at  timestamptz NOT NULL DEFAULT now()
);
