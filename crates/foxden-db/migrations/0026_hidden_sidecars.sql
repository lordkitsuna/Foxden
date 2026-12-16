-- ADR 0023: sidecar files in media folders an administrator deleted
-- through the API; scans leave them out (the files stay).
ALTER TABLE item_files ADD COLUMN hidden_sidecars text[] NOT NULL DEFAULT '{}';
