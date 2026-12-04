-- Libraries (Jellyfin's virtual folders, which it keeps as directories
-- root/default/<Name> with .mblink shortcuts and options.xml), ADR 0014.
CREATE TABLE libraries (
    -- The library's CollectionFolder item id, fixed at creation.
    id            uuid PRIMARY KEY,
    name          text NOT NULL UNIQUE CHECK (name <> ''),
    library_type  text CHECK (library_type IN (
        'movies', 'tvshows', 'music', 'musicvideos', 'homevideos', 'boxsets', 'books', 'mixed'
    )),
    -- LibraryOptions with Jellyfin's property names; the media folders are
    -- its PathInfos.
    options       jsonb NOT NULL DEFAULT '{}'
);
