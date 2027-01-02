-- 1. Minecraft Profiles / Instances
CREATE TABLE IF NOT EXISTS instances (
    id TEXT PRIMARY KEY,              -- UUID or slug
    name TEXT NOT NULL,
    mc_version TEXT NOT NULL,         -- e.g., "1.21.4"
    loader TEXT NOT NULL,             -- "vanilla", "fabric", "neoforge", "quilt"
    loader_version TEXT,
    path TEXT NOT NULL UNIQUE,        -- Local folder path for this instance
    playtime_seconds INTEGER DEFAULT 0,
    last_played_at DATETIME,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

-- 2. Installed Mods / Shaders / Resource Packs per Instance
CREATE TABLE IF NOT EXISTS instance_projects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    instance_id TEXT NOT NULL,
    modrinth_project_id TEXT NOT NULL,
    modrinth_version_id TEXT NOT NULL,
    project_type TEXT NOT NULL,       -- "mod", "shader", "resourcepack"
    file_name TEXT NOT NULL,          -- e.g., "sodium-fabric-0.6.0.jar"
    enabled BOOLEAN DEFAULT 1,
    FOREIGN KEY (instance_id) REFERENCES instances(id) ON DELETE CASCADE
);

-- 3. Global App Settings (Key-Value)
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Default settings
INSERT OR IGNORE INTO settings (key, value) VALUES ('renderer', 'gpu');
INSERT OR IGNORE INTO settings (key, value) VALUES ('close_on_launch', 'false');
