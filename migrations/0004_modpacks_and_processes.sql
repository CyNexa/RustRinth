-- Modpack linkage & per-instance launch overrides
ALTER TABLE instances ADD COLUMN icon_path TEXT;
ALTER TABLE instances ADD COLUMN linked_project_id TEXT;
ALTER TABLE instances ADD COLUMN linked_version_id TEXT;
ALTER TABLE instances ADD COLUMN override_java_path TEXT;
ALTER TABLE instances ADD COLUMN override_max_memory_mb INTEGER;
ALTER TABLE instances ADD COLUMN override_jvm_args TEXT;        -- JSON array of strings
ALTER TABLE instances ADD COLUMN hook_pre_launch TEXT;
ALTER TABLE instances ADD COLUMN hook_wrapper TEXT;
ALTER TABLE instances ADD COLUMN hook_post_exit TEXT;

-- Active spawned Minecraft processes (crash/playtime recovery)
CREATE TABLE IF NOT EXISTS processes (
    pid INTEGER PRIMARY KEY,
    instance_id TEXT NOT NULL,
    start_time INTEGER NOT NULL,
    executable TEXT NOT NULL,
    FOREIGN KEY (instance_id) REFERENCES instances(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_processes_instance ON processes(instance_id);
