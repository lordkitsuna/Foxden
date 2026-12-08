-- ADR 0031: the episode files whose audio was compared for intros and
-- credits, as they were then (their date_modified), so a later run only
-- compares seasons with new or changed episodes again.
CREATE TABLE segment_analysis (
    item_id        uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    date_modified  timestamptz NOT NULL,
    analysed_at    timestamptz NOT NULL DEFAULT now()
);
