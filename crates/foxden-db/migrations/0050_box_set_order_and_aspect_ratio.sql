-- P35 (audit 2026-12-27): two fields Jellyfin keeps in its Data blob that
-- were read or posted and then dropped.

-- Collections: their display order (`BoxSet.DisplayOrder`, an `ItemSortBy`
-- name; Jellyfin's default `PremiereDate`), which the metadata editor
-- sets and which orders the collection's items. A family side table as
-- `series` is for a series' display order.
CREATE TABLE box_sets (
    item_id        uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    display_order  text
);

INSERT INTO box_sets (item_id, display_order)
SELECT id, 'PremiereDate' FROM items WHERE kind = 'BoxSet';

-- Videos: the aspect ratio the NFO (`<aspectratio>`) or the metadata
-- editor gives (`Video.AspectRatio`, free text such as `2.35:1`); not the
-- streams' own, which media_streams keeps.
ALTER TABLE items ADD COLUMN aspect_ratio text;
