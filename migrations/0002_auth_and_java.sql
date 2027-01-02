-- Discovered or auto-installed Java runtimes keyed by major version (e.g., 8, 17, 21)
CREATE TABLE IF NOT EXISTS java_versions (
    major_version INTEGER PRIMARY KEY,
    full_version TEXT NOT NULL,
    architecture TEXT NOT NULL,              -- e.g., "x86_64", "aarch64"
    path TEXT NOT NULL,                      -- path to java / javaw.exe
    source TEXT NOT NULL DEFAULT 'detected'  -- "detected" | "azul_zulu" | "manual"
);

-- Minecraft accounts (partial unique index allows multiple inactive accounts, at most one active)
CREATE TABLE IF NOT EXISTS minecraft_users (
    uuid TEXT PRIMARY KEY,
    active INTEGER NOT NULL DEFAULT 0,
    username TEXT NOT NULL,
    access_token TEXT NOT NULL,
    refresh_token TEXT NOT NULL,
    expires INTEGER NOT NULL                 -- Unix timestamp (seconds)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_minecraft_users_active_one
    ON minecraft_users(active) WHERE active = 1;

-- P-256 ECDSA PoP device token for Xbox / SISU authentication
CREATE TABLE IF NOT EXISTS minecraft_device_tokens (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    uuid TEXT NOT NULL,
    private_key_pem TEXT NOT NULL,
    x TEXT NOT NULL,
    y TEXT NOT NULL,
    issue_instant INTEGER NOT NULL,
    not_after INTEGER NOT NULL,
    token TEXT NOT NULL,
    display_claims_json TEXT NOT NULL
);

-- Extra global launcher defaults
INSERT OR IGNORE INTO settings (key, value) VALUES ('default_max_memory_mb', '4096');
INSERT OR IGNORE INTO settings (key, value) VALUES ('default_resolution_w', '854');
INSERT OR IGNORE INTO settings (key, value) VALUES ('default_resolution_h', '480');
INSERT OR IGNORE INTO settings (key, value) VALUES ('custom_java_args', '');
INSERT OR IGNORE INTO settings (key, value) VALUES ('instances_dir', '');
