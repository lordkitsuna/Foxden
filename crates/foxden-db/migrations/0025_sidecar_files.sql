-- P11.5c2b2: the sidecar files (external subtitles, then external audio)
-- matched to a video when it was last probed (Jellyfin's
-- `Video.SubtitleFiles` and `AudioFiles`); a scan that finds another set
-- probes the video again. Videos with sidecars probe once more to fill it.
ALTER TABLE item_files ADD COLUMN sidecar_files text[] NOT NULL DEFAULT '{}';
