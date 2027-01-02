-- Track hashes, sizes, relative path, and update/dependency metadata
ALTER TABLE instance_projects ADD COLUMN rel_path TEXT;        -- e.g., "mods/sodium.jar"
ALTER TABLE instance_projects ADD COLUMN sha1 TEXT;
ALTER TABLE instance_projects ADD COLUMN sha512 TEXT;
ALTER TABLE instance_projects ADD COLUMN file_size INTEGER;
ALTER TABLE instance_projects ADD COLUMN is_dependency INTEGER NOT NULL DEFAULT 0;
ALTER TABLE instance_projects ADD COLUMN installed_at DATETIME DEFAULT CURRENT_TIMESTAMP;

CREATE UNIQUE INDEX IF NOT EXISTS idx_instance_projects_unique_file
    ON instance_projects(instance_id, file_name);

-- Generic TTL cache for Modrinth tags, project metadata, and launcher-meta manifests
CREATE TABLE IF NOT EXISTS cache (
    id TEXT NOT NULL,
    data_type TEXT NOT NULL,            -- e.g., "project", "tags_loader", "meta_minecraft"
    alias TEXT,
    data TEXT NOT NULL,                 -- JSON payload
    expires_at INTEGER NOT NULL,        -- Unix timestamp (seconds)
    PRIMARY KEY (id, data_type)
);
CREATE INDEX IF NOT EXISTS idx_cache_expires ON cache(expires_at);
