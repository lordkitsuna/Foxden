-- Library items (ADR 0004): a core table with the columns list queries filter,
-- sort and join on; family side tables for typed per-kind data; normalized
-- many-valued data; an ancestor closure table; full-text and trigram search.
-- Source: Jellyfin BaseItemEntity and related entities.

CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE TABLE items (
    -- Jellyfin's item id: MD5(type name + path), see docs/wire-format.md.
    id                              uuid PRIMARY KEY,
    kind                            text NOT NULL CHECK (kind IN (
        'AggregateFolder', 'Audio', 'AudioBook', 'BasePluginFolder', 'Book', 'BoxSet',
        'Channel', 'ChannelFolderItem', 'CollectionFolder', 'Episode', 'Folder', 'Genre',
        'ManualPlaylistsFolder', 'Movie', 'LiveTvChannel', 'LiveTvProgram', 'MusicAlbum',
        'MusicArtist', 'MusicGenre', 'MusicVideo', 'Person', 'Photo', 'PhotoAlbum',
        'Playlist', 'PlaylistsFolder', 'Program', 'Recording', 'Season', 'Series',
        'Studio', 'Trailer', 'TvChannel', 'TvProgram', 'UserRootFolder', 'UserView',
        'Video', 'Year'
    )),
    parent_id                       uuid REFERENCES items (id) ON DELETE CASCADE,
    -- The library (CollectionFolder) the item belongs to.
    top_parent_id                   uuid REFERENCES items (id) ON DELETE SET NULL,
    -- Extras (trailers, featurettes, ...) point at the item they belong to.
    owner_id                        uuid REFERENCES items (id) ON DELETE CASCADE,
    extra_type                      text CHECK (extra_type IN (
        'Unknown', 'Clip', 'Trailer', 'BehindTheScenes', 'DeletedScene', 'Interview',
        'Scene', 'Sample', 'ThemeSong', 'ThemeVideo', 'Featurette', 'Short'
    )),
    -- TV links, filtered and joined by episode/next-up queries.
    series_id                       uuid REFERENCES items (id) ON DELETE CASCADE,
    season_id                       uuid REFERENCES items (id) ON DELETE SET NULL,
    series_name                     text,
    season_name                     text,
    is_folder                       boolean NOT NULL DEFAULT false,
    is_virtual                      boolean NOT NULL DEFAULT false,
    is_locked                       boolean NOT NULL DEFAULT false,
    media_type                      text CHECK (media_type IN ('Unknown', 'Video', 'Audio', 'Photo', 'Book')),
    name                            text NOT NULL DEFAULT '',
    original_title                  text,
    sort_name                       text NOT NULL DEFAULT '',
    forced_sort_name                text,
    path                            text,
    presentation_unique_key         text,
    series_presentation_unique_key  text,
    overview                        text,
    tagline                         text,
    official_rating                 text,
    custom_rating                   text,
    community_rating                real,
    critic_rating                   real,
    inherited_parental_rating_value      integer,
    inherited_parental_rating_sub_value  integer,
    unrated_type                    text,
    premiere_date                   timestamptz,
    production_year                 integer,
    start_date                      timestamptz,
    end_date                        timestamptz,
    index_number                    integer,
    parent_index_number             integer,
    run_time_ticks                  bigint,
    preferred_metadata_language     text,
    preferred_metadata_country_code text,
    production_locations            text[] NOT NULL DEFAULT '{}',
    locked_fields                   text[] NOT NULL DEFAULT '{}' CHECK (locked_fields <@ ARRAY[
        'Cast', 'Genres', 'ProductionLocations', 'Studios', 'Tags', 'Name', 'Overview',
        'Runtime', 'OfficialRating'
    ]::text[]),
    date_created                    timestamptz NOT NULL DEFAULT now(),
    date_modified                   timestamptz NOT NULL DEFAULT now(),
    date_last_refreshed             timestamptz,
    date_last_saved                 timestamptz,
    -- Folders: when media was last added below them (Latest, sort).
    date_last_media_added           timestamptz,
    -- Rarely used provider fields only (remote trailers, ...).
    data                            jsonb,
    search                          tsvector GENERATED ALWAYS AS (
        to_tsvector('simple',
            coalesce(name, '') || ' ' || coalesce(original_title, '') || ' '
            || coalesce(series_name, ''))
    ) STORED
);

CREATE INDEX items_parent ON items (parent_id);
CREATE INDEX items_library_kind ON items (top_parent_id, kind);
CREATE INDEX items_kind_sort_name ON items (kind, sort_name);
CREATE INDEX items_kind_date_created ON items (kind, date_created DESC);
CREATE INDEX items_path ON items (path);
CREATE INDEX items_presentation_key ON items (presentation_unique_key);
CREATE INDEX items_series_key ON items (kind, series_presentation_unique_key);
CREATE INDEX items_series_order ON items (series_id, parent_index_number, index_number);
CREATE INDEX items_season ON items (season_id);
CREATE INDEX items_owner ON items (owner_id) WHERE owner_id IS NOT NULL;
CREATE INDEX items_search ON items USING gin (search);
CREATE INDEX items_name_trgm ON items USING gin (name gin_trgm_ops);

-- Episodes: data with no column in Jellyfin's table (kept in its Data blob).
CREATE TABLE episodes (
    item_id              uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    -- Last episode of a multi-episode file (S01E01-E03 → 3).
    index_number_end     integer,
    airs_before_season   integer,
    airs_after_season    integer,
    airs_before_episode  integer
);

CREATE TABLE series (
    item_id        uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    status         text CHECK (status IN ('Continuing', 'Ended', 'Unreleased')),
    air_days       text[] NOT NULL DEFAULT '{}',
    air_time       text,
    display_order  text
);

-- Audio tracks and albums: loudness data.
CREATE TABLE audio_items (
    item_id            uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    album              text,
    lufs               real,
    normalization_gain real
);

-- Facts about the media file behind an item (size, dimensions), also used by
-- the scanner to detect changes.
CREATE TABLE item_files (
    item_id        uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    size           bigint,
    file_modified  timestamptz,
    container      text,
    width          integer,
    height         integer,
    total_bitrate  integer
);

-- Ancestor closure: one row per (item, ancestor), depth 1 = direct parent.
CREATE TABLE item_ancestors (
    item_id      uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    ancestor_id  uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    depth        integer NOT NULL CHECK (depth >= 1),
    PRIMARY KEY (item_id, ancestor_id)
);

CREATE INDEX item_ancestors_ancestor ON item_ancestors (ancestor_id, item_id);

-- Genres, studios, tags and artists (Jellyfin ItemValues).
CREATE TABLE item_values (
    id     bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind   text NOT NULL CHECK (kind IN (
        'Artist', 'AlbumArtist', 'Genre', 'Studio', 'Tag', 'InheritedTag'
    )),
    value  text NOT NULL,
    UNIQUE (kind, value)
);

CREATE INDEX item_values_kind_lower ON item_values (kind, lower(value));

CREATE TABLE item_value_links (
    item_id   uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    value_id  bigint NOT NULL REFERENCES item_values (id) ON DELETE CASCADE,
    -- Order as listed (the first artist is the primary one).
    position  integer NOT NULL DEFAULT 0,
    PRIMARY KEY (item_id, value_id)
);

CREATE INDEX item_value_links_value ON item_value_links (value_id, item_id);

CREATE TABLE people (
    id    uuid PRIMARY KEY,
    name  text NOT NULL UNIQUE
);

CREATE INDEX people_name_trgm ON people USING gin (name gin_trgm_ops);

CREATE TABLE item_people (
    item_id     uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    person_id   uuid NOT NULL REFERENCES people (id) ON DELETE CASCADE,
    kind        text NOT NULL CHECK (kind IN (
        'Unknown', 'Actor', 'Director', 'Composer', 'Writer', 'GuestStar', 'Producer',
        'Conductor', 'Lyricist', 'Arranger', 'Engineer', 'Mixer', 'Remixer', 'Creator',
        'Artist', 'AlbumArtist', 'Author', 'Illustrator', 'Penciller', 'Inker', 'Colorist',
        'Letterer', 'CoverArtist', 'Editor', 'Translator'
    )),
    role        text,
    -- Order in the item's cast list.
    list_order  integer NOT NULL,
    sort_order  integer,
    PRIMARY KEY (item_id, list_order)
);

CREATE INDEX item_people_person ON item_people (person_id, item_id);

-- Provider ids (Tvdb, Tmdb, Imdb, ...), looked up both ways.
CREATE TABLE item_provider_ids (
    item_id   uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    provider  text NOT NULL,
    value     text NOT NULL,
    PRIMARY KEY (item_id, provider)
);

CREATE INDEX item_provider_ids_lookup ON item_provider_ids (provider, value);
