-- Media streams, chapters, attachments, images, trickplay, media segments,
-- keyframes and per-user item data. Source: Jellyfin MediaStreamInfo,
-- Chapter, AttachmentStreamInfo, BaseItemImageInfo, TrickplayInfo,
-- MediaSegment, KeyframeData and UserData entities.

CREATE TABLE media_streams (
    item_id                  uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    stream_index             integer NOT NULL,
    stream_type              text NOT NULL CHECK (stream_type IN (
        'Audio', 'Video', 'Subtitle', 'EmbeddedImage', 'Data', 'Lyric'
    )),
    codec                    text,
    codec_tag                text,
    profile                  text,
    level                    real,
    language                 text,
    title                    text,
    comment                  text,
    -- External streams (sidecar subtitles, ...).
    path                     text,
    is_external              boolean NOT NULL DEFAULT false,
    is_default               boolean NOT NULL DEFAULT false,
    is_forced                boolean NOT NULL DEFAULT false,
    is_hearing_impaired      boolean,
    bit_rate                 integer,
    -- Audio
    channels                 integer,
    channel_layout           text,
    sample_rate              integer,
    -- Video
    width                    integer,
    height                   integer,
    aspect_ratio             text,
    is_interlaced            boolean,
    is_anamorphic            boolean,
    average_frame_rate       real,
    real_frame_rate          real,
    pixel_format             text,
    bit_depth                integer,
    ref_frames               integer,
    rotation                 integer,
    time_base                text,
    codec_time_base          text,
    nal_length_size          text,
    is_avc                   boolean,
    color_primaries          text,
    color_space              text,
    color_transfer           text,
    -- Dolby Vision configuration record and HDR10+.
    dv_version_major         integer,
    dv_version_minor         integer,
    dv_profile               integer,
    dv_level                 integer,
    rpu_present_flag         integer,
    el_present_flag          integer,
    bl_present_flag          integer,
    dv_bl_signal_compatibility_id integer,
    hdr10_plus_present_flag  boolean,
    PRIMARY KEY (item_id, stream_index)
);

CREATE INDEX media_streams_type_language ON media_streams (stream_type, language);

CREATE TABLE chapters (
    item_id              uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    chapter_index        integer NOT NULL,
    start_position_ticks bigint NOT NULL,
    name                 text,
    image_path           text,
    image_date_modified  timestamptz,
    PRIMARY KEY (item_id, chapter_index)
);

CREATE TABLE attachments (
    item_id          uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    attachment_index integer NOT NULL,
    codec            text,
    codec_tag        text,
    comment          text,
    file_name        text,
    mime_type        text,
    PRIMARY KEY (item_id, attachment_index)
);

CREATE TABLE item_images (
    id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    item_id        uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    image_type     text NOT NULL CHECK (image_type IN (
        'Primary', 'Art', 'Backdrop', 'Banner', 'Logo', 'Thumb', 'Disc', 'Box',
        'Screenshot', 'Menu', 'Chapter', 'BoxRear', 'Profile'
    )),
    -- Order among images of the same type (backdrops 0, 1, ...).
    image_index    integer NOT NULL DEFAULT 0,
    path           text NOT NULL,
    date_modified  timestamptz,
    width          integer NOT NULL DEFAULT 0,
    height         integer NOT NULL DEFAULT 0,
    blurhash       text,
    UNIQUE (item_id, image_type, image_index)
);

-- Trickplay tile sets, one per thumbnail width.
CREATE TABLE trickplay_infos (
    item_id          uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    width            integer NOT NULL,
    height           integer NOT NULL,
    tile_width       integer NOT NULL,
    tile_height      integer NOT NULL,
    thumbnail_count  integer NOT NULL,
    interval         integer NOT NULL,
    bandwidth        integer NOT NULL,
    PRIMARY KEY (item_id, width)
);

CREATE TABLE media_segments (
    id                   uuid PRIMARY KEY,
    item_id              uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    segment_type         text NOT NULL CHECK (segment_type IN (
        'Unknown', 'Commercial', 'Preview', 'Recap', 'Outro', 'Intro'
    )),
    start_ticks          bigint NOT NULL,
    end_ticks            bigint NOT NULL CHECK (end_ticks >= start_ticks),
    segment_provider_id  text NOT NULL
);

CREATE INDEX media_segments_item ON media_segments (item_id, start_ticks);

CREATE TABLE keyframes (
    item_id         uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    total_duration  bigint NOT NULL,
    keyframe_ticks  bigint[] NOT NULL DEFAULT '{}'
);

-- User data survives an item being re-created (a file replaced under a new
-- extension gets a new item id), so it is keyed by the item's user data key
-- (provider-based when known, else the item id), as Jellyfin's CustomDataKey.
ALTER TABLE items ADD COLUMN user_data_key text;
UPDATE items SET user_data_key = id::text WHERE user_data_key IS NULL;
ALTER TABLE items ALTER COLUMN user_data_key SET NOT NULL;
CREATE INDEX items_user_data_key ON items (user_data_key);

-- An insert without a key uses the item id.
CREATE FUNCTION items_default_user_data_key() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    NEW.user_data_key := coalesce(NEW.user_data_key, NEW.id::text);
    RETURN NEW;
END;
$$;

CREATE TRIGGER items_default_user_data_key
    BEFORE INSERT ON items
    FOR EACH ROW EXECUTE FUNCTION items_default_user_data_key();

CREATE TABLE user_data (
    user_id                 uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    data_key                text NOT NULL,
    played                  boolean NOT NULL DEFAULT false,
    play_count              integer NOT NULL DEFAULT 0,
    playback_position_ticks bigint NOT NULL DEFAULT 0,
    last_played_date        timestamptz,
    is_favorite             boolean NOT NULL DEFAULT false,
    rating                  double precision,
    likes                   boolean,
    audio_stream_index      integer,
    subtitle_stream_index   integer,
    -- Set when no item uses the key any more; pruned after it passes.
    retention_date          timestamptz,
    PRIMARY KEY (user_id, data_key)
);

CREATE INDEX user_data_resume ON user_data (user_id, last_played_date DESC)
    WHERE playback_position_ticks > 0;
CREATE INDEX user_data_favorites ON user_data (user_id) WHERE is_favorite;
