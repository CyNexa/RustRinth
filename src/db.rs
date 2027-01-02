//! SQLite database layer powered by `sqlx`.
//!
//! If you're coming from JS/Python:
//! - `SqlitePool` is a thread-safe connection pool (internally reference-counted with `Arc`,
//!   so calling `.clone()` on `Database` is cheap and shares the same pool).
//! - `#[derive(FromRow)]` auto-generates code that maps SQL columns onto Rust struct fields.
//! - `?` propagates errors up the call stack, similar to letting an exception bubble in JS/Python,
//!   except every fallible return type is explicit (`Result<T, E>`).

use anyhow::{Context, Result, bail};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{FromRow, SqlitePool};
use std::collections::HashMap;
use std::fmt;
use std::path::Path;

/// Typed view over the global `settings` key-value table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSettings {
    pub close_on_launch: bool,
    pub default_max_memory_mb: u32,
    pub default_resolution_w: u32,
    pub default_resolution_h: u32,
    pub custom_java_args: String,
    pub instances_dir: String,
    pub theme: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            close_on_launch: false,
            default_max_memory_mb: 4096,
            default_resolution_w: 854,
            default_resolution_h: 480,
            custom_java_args: String::new(),
            instances_dir: String::new(),
            theme: "dark".to_string(),
        }
    }
}

/// Row model for the `instances` table.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: Option<String>,
    pub path: String,
    pub playtime_seconds: Option<i64>,
    pub last_played_at: Option<String>,
    pub created_at: Option<String>,
    pub icon_path: Option<String>,
    pub linked_project_id: Option<String>,
    pub linked_version_id: Option<String>,
    pub override_java_path: Option<String>,
    pub override_max_memory_mb: Option<i64>,
    pub override_jvm_args: Option<String>,
    pub hook_pre_launch: Option<String>,
    pub hook_wrapper: Option<String>,
    pub hook_post_exit: Option<String>,
}

/// Per-instance launch overrides and lifecycle hooks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceOverrides {
    pub override_java_path: Option<String>,
    pub override_max_memory_mb: Option<i64>,
    pub override_jvm_args: Option<String>,
    pub hook_pre_launch: Option<String>,
    pub hook_wrapper: Option<String>,
    pub hook_post_exit: Option<String>,
}

/// Row model for the `instance_projects` table.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct InstanceProject {
    pub id: i64,
    pub instance_id: String,
    pub modrinth_project_id: String,
    pub modrinth_version_id: String,
    pub project_type: String,
    pub file_name: String,
    pub enabled: bool,
    pub rel_path: Option<String>,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
    pub file_size: Option<i64>,
    pub is_dependency: bool,
    pub installed_at: Option<String>,
}

/// Row model for the `java_versions` table.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct JavaVersionRecord {
    pub major_version: i64,
    pub full_version: String,
    pub architecture: String,
    pub path: String,
    pub source: String,
}

/// Row model for the `minecraft_users` table.
///
/// Implements a custom [`fmt::Debug`] that redacts OAuth/session tokens.
#[derive(Clone, PartialEq, Eq, FromRow)]
pub struct MinecraftUser {
    pub uuid: String,
    pub active: bool,
    pub username: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires: i64,
}

impl fmt::Debug for MinecraftUser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MinecraftUser")
            .field("uuid", &self.uuid)
            .field("active", &self.active)
            .field("username", &self.username)
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .field("expires", &self.expires)
            .finish()
    }
}

/// Row model for the `processes` table tracking running Minecraft processes.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct ProcessRecord {
    pub pid: i64,
    pub instance_id: String,
    pub start_time: i64,
    pub executable: String,
}

/// Lightweight handle around the SQLite connection pool.
#[derive(Clone, Debug)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /// Opens (or creates) the SQLite database file at `path`, enables WAL mode,
    /// and runs embedded migrations.
    pub async fn connect(path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .pragma("cache_size", "-2000")
            .pragma("temp_store", "MEMORY");

        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await
            .with_context(|| format!("Failed to open SQLite database at {}", path.display()))?;

        let db = Self { pool };
        db.run_migrations().await?;
        Ok(db)
    }

    /// Creates an isolated in-memory SQLite database (handy for unit tests).
    ///
    /// `max_connections(1)` is important because each connection to `sqlite::memory:`
    /// otherwise gets its own separate, empty database.
    #[cfg(test)]
    pub async fn connect_in_memory() -> Result<Self> {
        use std::str::FromStr;
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .context("Failed to open in-memory SQLite database")?;

        let db = Self { pool };
        db.run_migrations().await?;
        Ok(db)
    }

    /// Runs all SQL migration files from `./migrations` embedded at compile time.
    async fn run_migrations(&self) -> Result<()> {
        sqlx::migrate!("./migrations")
            .run(&self.pool)
            .await
            .context("Failed to run SQLite migrations")?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------

    /// Reads a single key from the `settings` table.
    #[cfg(test)]
    pub async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .with_context(|| format!("Failed to read setting '{key}'"))?;

        Ok(row.map(|(value,)| value))
    }

    /// Inserts or updates a single key-value pair in the `settings` table.
    pub async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await
        .with_context(|| format!("Failed to write setting '{key}'"))?;

        Ok(())
    }

    /// Loads strongly-typed global settings in a single query, falling back to
    /// defaults if keys are missing or invalid.
    pub async fn get_settings(&self) -> Result<AppSettings> {
        let defaults = AppSettings::default();
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT key, value FROM settings")
            .fetch_all(&self.pool)
            .await
            .context("Failed to load settings")?;

        let mut map: HashMap<String, String> = rows.into_iter().collect();

        let close_on_launch = map
            .remove("close_on_launch")
            .map(|v| v == "true")
            .unwrap_or(defaults.close_on_launch);

        let default_max_memory_mb = map
            .remove("default_max_memory_mb")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(defaults.default_max_memory_mb);

        let default_resolution_w = map
            .remove("default_resolution_w")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(defaults.default_resolution_w);

        let default_resolution_h = map
            .remove("default_resolution_h")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(defaults.default_resolution_h);

        let custom_java_args = map
            .remove("custom_java_args")
            .unwrap_or(defaults.custom_java_args);

        let instances_dir = map
            .remove("instances_dir")
            .unwrap_or(defaults.instances_dir);

        let theme = map
            .remove("theme")
            .map(|v| match v.trim().to_ascii_lowercase().as_str() {
                "oled" => "oled".to_string(),
                _ => "dark".to_string(),
            })
            .unwrap_or(defaults.theme);

        Ok(AppSettings {
            close_on_launch,
            default_max_memory_mb,
            default_resolution_w,
            default_resolution_h,
            custom_java_args,
            instances_dir,
            theme,
        })
    }

    /// Persists the `close_on_launch` preference (`"true"` or `"false"`).
    pub async fn set_close_on_launch(&self, enabled: bool) -> Result<()> {
        let value = if enabled { "true" } else { "false" };
        self.set_setting("close_on_launch", value).await
    }

    /// Persists the default maximum heap size in megabytes.
    pub async fn set_default_max_memory_mb(&self, mb: u32) -> Result<()> {
        self.set_setting("default_max_memory_mb", &mb.to_string())
            .await
    }

    /// Persists the default Minecraft window resolution.
    pub async fn set_default_resolution(&self, width: u32, height: u32) -> Result<()> {
        self.set_setting("default_resolution_w", &width.to_string())
            .await?;
        self.set_setting("default_resolution_h", &height.to_string())
            .await
    }

    /// Persists custom global JVM arguments.
    pub async fn set_custom_java_args(&self, args: &str) -> Result<()> {
        self.set_setting("custom_java_args", args).await
    }

    /// Persists the UI theme preference (`"dark"` or `"oled"`).
    pub async fn set_theme(&self, theme: &str) -> Result<()> {
        let value = match theme.trim().to_ascii_lowercase().as_str() {
            "oled" => "oled",
            _ => "dark",
        };
        self.set_setting("theme", value).await
    }

    // -----------------------------------------------------------------------
    // Instances
    // -----------------------------------------------------------------------

    /// Inserts a new Minecraft instance row.
    pub async fn insert_instance(&self, instance: &Instance) -> Result<()> {
        sqlx::query(
            "INSERT INTO instances (
                id, name, mc_version, loader, loader_version, path,
                playtime_seconds, last_played_at,
                icon_path, linked_project_id, linked_version_id,
                override_java_path, override_max_memory_mb, override_jvm_args,
                hook_pre_launch, hook_wrapper, hook_post_exit
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&instance.id)
        .bind(&instance.name)
        .bind(&instance.mc_version)
        .bind(&instance.loader)
        .bind(&instance.loader_version)
        .bind(&instance.path)
        .bind(instance.playtime_seconds.unwrap_or(0))
        .bind(&instance.last_played_at)
        .bind(&instance.icon_path)
        .bind(&instance.linked_project_id)
        .bind(&instance.linked_version_id)
        .bind(&instance.override_java_path)
        .bind(instance.override_max_memory_mb)
        .bind(&instance.override_jvm_args)
        .bind(&instance.hook_pre_launch)
        .bind(&instance.hook_wrapper)
        .bind(&instance.hook_post_exit)
        .execute(&self.pool)
        .await
        .with_context(|| format!("Failed to insert instance '{}'", instance.id))?;

        Ok(())
    }

    /// Fetches a single instance by its ID.
    #[cfg(test)]
    pub async fn get_instance(&self, id: &str) -> Result<Option<Instance>> {
        sqlx::query_as::<_, Instance>(
            "SELECT id, name, mc_version, loader, loader_version, path,
                    playtime_seconds, last_played_at, created_at,
                    icon_path, linked_project_id, linked_version_id,
                    override_java_path, override_max_memory_mb, override_jvm_args,
                    hook_pre_launch, hook_wrapper, hook_post_exit
             FROM instances
             WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("Failed to fetch instance '{id}'"))
    }

    /// Returns all saved Minecraft instances ordered by creation date.
    pub async fn list_instances(&self) -> Result<Vec<Instance>> {
        sqlx::query_as::<_, Instance>(
            "SELECT id, name, mc_version, loader, loader_version, path,
                    playtime_seconds, last_played_at, created_at,
                    icon_path, linked_project_id, linked_version_id,
                    override_java_path, override_max_memory_mb, override_jvm_args,
                    hook_pre_launch, hook_wrapper, hook_post_exit
             FROM instances
             ORDER BY created_at DESC",
        )
        .fetch_all(&self.pool)
        .await
        .context("Failed to list instances")
    }

    /// Updates per-instance launch overrides and lifecycle hooks.
    pub async fn update_instance_overrides(
        &self,
        id: &str,
        overrides: &InstanceOverrides,
    ) -> Result<()> {
        let result = sqlx::query(
            "UPDATE instances
             SET override_java_path = ?,
                 override_max_memory_mb = ?,
                 override_jvm_args = ?,
                 hook_pre_launch = ?,
                 hook_wrapper = ?,
                 hook_post_exit = ?
             WHERE id = ?",
        )
        .bind(&overrides.override_java_path)
        .bind(overrides.override_max_memory_mb)
        .bind(&overrides.override_jvm_args)
        .bind(&overrides.hook_pre_launch)
        .bind(&overrides.hook_wrapper)
        .bind(&overrides.hook_post_exit)
        .bind(id)
        .execute(&self.pool)
        .await
        .with_context(|| format!("Failed to update overrides for instance '{id}'"))?;

        if result.rows_affected() == 0 {
            bail!("Instance '{id}' not found");
        }
        Ok(())
    }

    /// Updates an instance's Minecraft version, mod loader, and loader version.
    pub async fn update_instance_version(
        &self,
        id: &str,
        mc_version: &str,
        loader: &str,
        loader_version: Option<&str>,
    ) -> Result<()> {
        let result = sqlx::query(
            "UPDATE instances
             SET mc_version = ?,
                 loader = ?,
                 loader_version = ?
             WHERE id = ?",
        )
        .bind(mc_version)
        .bind(loader)
        .bind(loader_version)
        .bind(id)
        .execute(&self.pool)
        .await
        .with_context(|| format!("Failed to update version for instance '{id}'"))?;

        if result.rows_affected() == 0 {
            bail!("Instance '{id}' not found");
        }
        Ok(())
    }

    /// Increments an instance's recorded playtime and updates `last_played_at`.
    pub async fn record_playtime(
        &self,
        id: &str,
        delta_seconds: i64,
        last_played_at: Option<&str>,
    ) -> Result<()> {
        let result = sqlx::query(
            "UPDATE instances
             SET playtime_seconds = COALESCE(playtime_seconds, 0) + ?,
                 last_played_at = COALESCE(?, CURRENT_TIMESTAMP)
             WHERE id = ?",
        )
        .bind(delta_seconds)
        .bind(last_played_at)
        .bind(id)
        .execute(&self.pool)
        .await
        .with_context(|| format!("Failed to record playtime for instance '{id}'"))?;

        if result.rows_affected() == 0 {
            bail!("Instance '{id}' not found");
        }
        Ok(())
    }

    /// Renames an instance after trimming and validating that the name is non-empty.
    pub async fn rename_instance(&self, id: &str, new_name: &str) -> Result<()> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            bail!("Instance name cannot be empty");
        }
        let result = sqlx::query("UPDATE instances SET name = ? WHERE id = ?")
            .bind(trimmed)
            .bind(id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("Failed to rename instance '{id}'"))?;

        if result.rows_affected() == 0 {
            bail!("Instance '{id}' not found");
        }
        Ok(())
    }

    /// Updates or clears an instance's custom icon path.
    pub async fn update_instance_icon(&self, id: &str, icon_path: Option<&str>) -> Result<()> {
        let result = sqlx::query("UPDATE instances SET icon_path = ? WHERE id = ?")
            .bind(icon_path)
            .bind(id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("Failed to update icon for instance '{id}'"))?;

        if result.rows_affected() == 0 {
            bail!("Instance '{id}' not found");
        }
        Ok(())
    }

    /// Deletes an instance and cascades deletion to its `instance_projects` and `processes`.
    pub async fn delete_instance(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM instances WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("Failed to delete instance '{id}'"))?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Instance Projects
    // -----------------------------------------------------------------------

    /// Lists all installed projects for the given instance.
    pub async fn list_instance_projects(&self, instance_id: &str) -> Result<Vec<InstanceProject>> {
        sqlx::query_as::<_, InstanceProject>(
            "SELECT id, instance_id, modrinth_project_id, modrinth_version_id,
                    project_type, file_name, enabled,
                    rel_path, sha1, sha512, file_size, is_dependency, installed_at
             FROM instance_projects
             WHERE instance_id = ?
             ORDER BY project_type ASC, file_name ASC",
        )
        .bind(instance_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("Failed to list projects for instance '{instance_id}'"))
    }

    /// Inserts or updates an installed project keyed uniquely on `(instance_id, file_name)`.
    /// Returns the row `id`.
    pub async fn upsert_instance_project(&self, project: &InstanceProject) -> Result<i64> {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO instance_projects (
                instance_id, modrinth_project_id, modrinth_version_id,
                project_type, file_name, enabled,
                rel_path, sha1, sha512, file_size, is_dependency
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(instance_id, file_name) DO UPDATE SET
                modrinth_project_id = excluded.modrinth_project_id,
                modrinth_version_id = excluded.modrinth_version_id,
                project_type = excluded.project_type,
                enabled = excluded.enabled,
                rel_path = excluded.rel_path,
                sha1 = excluded.sha1,
                sha512 = excluded.sha512,
                file_size = excluded.file_size,
                is_dependency = excluded.is_dependency
            RETURNING id",
        )
        .bind(&project.instance_id)
        .bind(&project.modrinth_project_id)
        .bind(&project.modrinth_version_id)
        .bind(&project.project_type)
        .bind(&project.file_name)
        .bind(project.enabled)
        .bind(&project.rel_path)
        .bind(&project.sha1)
        .bind(&project.sha512)
        .bind(project.file_size)
        .bind(project.is_dependency)
        .fetch_one(&self.pool)
        .await
        .with_context(|| {
            format!(
                "Failed to upsert project '{}' in instance '{}'",
                project.file_name, project.instance_id
            )
        })?;

        Ok(id)
    }

    /// Enables or disables an installed project row.
    pub async fn set_project_enabled(&self, id: i64, enabled: bool) -> Result<()> {
        let result = sqlx::query("UPDATE instance_projects SET enabled = ? WHERE id = ?")
            .bind(enabled)
            .bind(id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("Failed to update enabled flag for project row {id}"))?;

        if result.rows_affected() == 0 {
            bail!("Instance project row {id} not found");
        }
        Ok(())
    }

    /// Removes an installed project row by ID.
    pub async fn remove_instance_project(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM instance_projects WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("Failed to remove instance project row {id}"))?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Java Versions
    // -----------------------------------------------------------------------

    /// Inserts or updates a Java runtime record keyed by `major_version`.
    pub async fn upsert_java_version(&self, record: &JavaVersionRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO java_versions (major_version, full_version, architecture, path, source)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(major_version) DO UPDATE SET
                 full_version = excluded.full_version,
                 architecture = excluded.architecture,
                 path = excluded.path,
                 source = excluded.source",
        )
        .bind(record.major_version)
        .bind(&record.full_version)
        .bind(&record.architecture)
        .bind(&record.path)
        .bind(&record.source)
        .execute(&self.pool)
        .await
        .with_context(|| format!("Failed to upsert Java version {}", record.major_version))?;
        Ok(())
    }

    /// Lists all known Java runtimes ordered by major version ascending.
    pub async fn list_java_versions(&self) -> Result<Vec<JavaVersionRecord>> {
        sqlx::query_as::<_, JavaVersionRecord>(
            "SELECT major_version, full_version, architecture, path, source
             FROM java_versions
             ORDER BY major_version ASC",
        )
        .fetch_all(&self.pool)
        .await
        .context("Failed to list Java versions")
    }

    /// Looks up a Java runtime by major version.
    pub async fn get_java_version(&self, major_version: i64) -> Result<Option<JavaVersionRecord>> {
        sqlx::query_as::<_, JavaVersionRecord>(
            "SELECT major_version, full_version, architecture, path, source
             FROM java_versions
             WHERE major_version = ?",
        )
        .bind(major_version)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("Failed to fetch Java version {major_version}"))
    }

    /// Removes a recorded Java runtime by major version.
    pub async fn delete_java_version(&self, major_version: i64) -> Result<()> {
        sqlx::query("DELETE FROM java_versions WHERE major_version = ?")
            .bind(major_version)
            .execute(&self.pool)
            .await
            .with_context(|| format!("Failed to delete Java version {major_version}"))?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Minecraft Users
    // -----------------------------------------------------------------------

    /// Inserts or updates a Minecraft account. If `user.active` is `true`, any
    /// previously active account is deactivated atomically in the same transaction.
    pub async fn upsert_minecraft_user(&self, user: &MinecraftUser) -> Result<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .context("Failed to begin transaction for upsert_minecraft_user")?;

        if user.active {
            sqlx::query("UPDATE minecraft_users SET active = 0 WHERE active = 1 AND uuid != ?")
                .bind(&user.uuid)
                .execute(&mut *tx)
                .await
                .context("Failed to deactivate previous Minecraft account")?;
        }

        sqlx::query(
            "INSERT INTO minecraft_users (uuid, active, username, access_token, refresh_token, expires)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(uuid) DO UPDATE SET
                 active = excluded.active,
                 username = excluded.username,
                 access_token = excluded.access_token,
                 refresh_token = excluded.refresh_token,
                 expires = excluded.expires",
        )
        .bind(&user.uuid)
        .bind(user.active)
        .bind(&user.username)
        .bind(&user.access_token)
        .bind(&user.refresh_token)
        .bind(user.expires)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("Failed to upsert Minecraft user '{}'", user.uuid))?;

        tx.commit()
            .await
            .context("Failed to commit upsert_minecraft_user transaction")?;
        Ok(())
    }

    /// Lists all saved Minecraft accounts (active first, then by username).
    pub async fn list_minecraft_users(&self) -> Result<Vec<MinecraftUser>> {
        sqlx::query_as::<_, MinecraftUser>(
            "SELECT uuid, active, username, access_token, refresh_token, expires
             FROM minecraft_users
             ORDER BY active DESC, username ASC",
        )
        .fetch_all(&self.pool)
        .await
        .context("Failed to list Minecraft users")
    }

    /// Returns the currently active Minecraft account, if any.
    pub async fn get_active_minecraft_user(&self) -> Result<Option<MinecraftUser>> {
        sqlx::query_as::<_, MinecraftUser>(
            "SELECT uuid, active, username, access_token, refresh_token, expires
             FROM minecraft_users
             WHERE active = 1",
        )
        .fetch_optional(&self.pool)
        .await
        .context("Failed to fetch active Minecraft user")
    }

    /// Marks the given account UUID as active and deactivates all others.
    pub async fn set_active_minecraft_user(&self, uuid: &str) -> Result<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .context("Failed to begin transaction for set_active_minecraft_user")?;

        sqlx::query("UPDATE minecraft_users SET active = 0 WHERE active = 1")
            .execute(&mut *tx)
            .await
            .context("Failed to clear active Minecraft user")?;

        let result = sqlx::query("UPDATE minecraft_users SET active = 1 WHERE uuid = ?")
            .bind(uuid)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("Failed to activate Minecraft user '{uuid}'"))?;

        if result.rows_affected() == 0 {
            bail!("Minecraft user '{uuid}' not found");
        }

        tx.commit()
            .await
            .context("Failed to commit set_active_minecraft_user transaction")?;
        Ok(())
    }

    /// Deletes a saved Minecraft account by UUID.
    pub async fn delete_minecraft_user(&self, uuid: &str) -> Result<()> {
        sqlx::query("DELETE FROM minecraft_users WHERE uuid = ?")
            .bind(uuid)
            .execute(&self.pool)
            .await
            .with_context(|| format!("Failed to delete Minecraft user '{uuid}'"))?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Running Processes
    // -----------------------------------------------------------------------

    /// Records a spawned Minecraft child process.
    pub async fn insert_process(&self, record: &ProcessRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO processes (pid, instance_id, start_time, executable)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(pid) DO UPDATE SET
                 instance_id = excluded.instance_id,
                 start_time = excluded.start_time,
                 executable = excluded.executable",
        )
        .bind(record.pid)
        .bind(&record.instance_id)
        .bind(record.start_time)
        .bind(&record.executable)
        .execute(&self.pool)
        .await
        .with_context(|| format!("Failed to insert process {}", record.pid))?;
        Ok(())
    }

    /// Removes a tracked process record by PID.
    pub async fn remove_process(&self, pid: i64) -> Result<()> {
        sqlx::query("DELETE FROM processes WHERE pid = ?")
            .bind(pid)
            .execute(&self.pool)
            .await
            .with_context(|| format!("Failed to remove process {pid}"))?;
        Ok(())
    }

    /// Only used where process restoration is unavailable.
    #[cfg(any(test, not(any(windows, target_os = "linux"))))]
    pub async fn clear_stale_processes(&self) -> Result<u64> {
        let result = sqlx::query("DELETE FROM processes")
            .execute(&self.pool)
            .await
            .context("Failed to clear stale processes")?;
        Ok(result.rows_affected())
    }

    /// Lists all tracked running Minecraft processes.
    #[cfg(any(test, windows, target_os = "linux"))]
    pub async fn list_processes(&self) -> Result<Vec<ProcessRecord>> {
        sqlx::query_as::<_, ProcessRecord>(
            "SELECT pid, instance_id, start_time, executable
             FROM processes
             ORDER BY start_time ASC",
        )
        .fetch_all(&self.pool)
        .await
        .context("Failed to list tracked processes")
    }

    // -----------------------------------------------------------------------
    // Cache
    // -----------------------------------------------------------------------

    /// Reads a non-expired JSON payload from the `cache` table.
    pub async fn get_cache(
        &self,
        id: &str,
        data_type: &str,
        now_ts: i64,
    ) -> Result<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT data FROM cache WHERE id = ? AND data_type = ? AND expires_at > ?",
        )
        .bind(id)
        .bind(data_type)
        .bind(now_ts)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("Failed to read cache entry ('{id}', '{data_type}')"))?;

        Ok(row.map(|(data,)| data))
    }

    /// Inserts or updates a cached JSON payload with an expiration Unix timestamp (seconds).
    pub async fn set_cache(
        &self,
        id: &str,
        data_type: &str,
        data: &str,
        expires_at: i64,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO cache (id, data_type, data, expires_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(id, data_type) DO UPDATE SET
                 data = excluded.data,
                 expires_at = excluded.expires_at",
        )
        .bind(id)
        .bind(data_type)
        .bind(data)
        .bind(expires_at)
        .execute(&self.pool)
        .await
        .with_context(|| format!("Failed to write cache entry ('{id}', '{data_type}')"))?;

        Ok(())
    }

    /// Deletes cached rows whose expiration timestamp is at or before `now_ts`.
    pub async fn prune_expired_cache(&self, now_ts: i64) -> Result<u64> {
        let result = sqlx::query("DELETE FROM cache WHERE expires_at <= ?")
            .bind(now_ts)
            .execute(&self.pool)
            .await
            .context("Failed to prune expired cache entries")?;
        Ok(result.rows_affected())
    }

    /// Deletes all rows from the `cache` table and returns the number of removed entries.
    pub async fn clear_cache(&self) -> Result<u64> {
        let result = sqlx::query("DELETE FROM cache")
            .execute(&self.pool)
            .await
            .context("Failed to clear cache")?;
        Ok(result.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_instance(id: &str, name: &str, path: &str) -> Instance {
        Instance {
            id: id.to_string(),
            name: name.to_string(),
            mc_version: "1.21.4".to_string(),
            loader: "fabric".to_string(),
            loader_version: Some("0.16.9".to_string()),
            path: path.to_string(),
            playtime_seconds: Some(0),
            last_played_at: None,
            created_at: None,
            icon_path: None,
            linked_project_id: None,
            linked_version_id: None,
            override_java_path: None,
            override_max_memory_mb: None,
            override_jvm_args: None,
            hook_pre_launch: None,
            hook_wrapper: None,
            hook_post_exit: None,
        }
    }

    #[tokio::test]
    async fn migrations_seed_default_settings() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        let settings = db.get_settings().await?;

        assert!(!settings.close_on_launch);
        assert_eq!(settings.default_max_memory_mb, 4096);
        assert_eq!(settings.default_resolution_w, 854);
        assert_eq!(settings.default_resolution_h, 480);
        assert_eq!(settings.custom_java_args, "");
        assert_eq!(settings.instances_dir, "");
        assert_eq!(settings.theme, "dark");
        assert_eq!(
            db.get_setting("close_on_launch").await?.as_deref(),
            Some("false")
        );
        Ok(())
    }

    #[tokio::test]
    async fn settings_updates_persist_across_reads() -> Result<()> {
        let db = Database::connect_in_memory().await?;

        db.set_close_on_launch(true).await?;
        db.set_default_max_memory_mb(8192).await?;
        db.set_default_resolution(1920, 1080).await?;
        db.set_custom_java_args("-XX:+UseG1GC").await?;
        db.set_setting("instances_dir", "D:/Games/Instances")
            .await?;
        db.set_theme("oled").await?;

        let settings = db.get_settings().await?;
        assert!(settings.close_on_launch);
        assert_eq!(settings.default_max_memory_mb, 8192);
        assert_eq!(settings.default_resolution_w, 1920);
        assert_eq!(settings.default_resolution_h, 1080);
        assert_eq!(settings.custom_java_args, "-XX:+UseG1GC");
        assert_eq!(settings.instances_dir, "D:/Games/Instances");
        assert_eq!(settings.theme, "oled");
        Ok(())
    }

    #[tokio::test]
    async fn set_theme_and_get_settings_normalize_values() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        assert_eq!(db.get_settings().await?.theme, "dark");

        db.set_theme("oled").await?;
        assert_eq!(db.get_setting("theme").await?.as_deref(), Some("oled"));
        assert_eq!(db.get_settings().await?.theme, "oled");

        db.set_theme("dark").await?;
        assert_eq!(db.get_setting("theme").await?.as_deref(), Some("dark"));
        assert_eq!(db.get_settings().await?.theme, "dark");

        db.set_theme("unknown").await?;
        assert_eq!(db.get_settings().await?.theme, "dark");

        db.set_setting("theme", "corrupt").await?;
        assert_eq!(db.get_settings().await?.theme, "dark");
        Ok(())
    }

    #[tokio::test]
    async fn file_backed_db_enables_wal_mode() -> Result<()> {
        let temp = tempfile::TempDir::new()?;
        let db_path = temp.path().join("test.db");
        let db = Database::connect(&db_path).await?;

        let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode;")
            .fetch_one(&db.pool)
            .await?;
        assert_eq!(mode.to_lowercase(), "wal");

        let (sync_mode,): (i64,) = sqlx::query_as("PRAGMA synchronous;")
            .fetch_one(&db.pool)
            .await?;
        assert_eq!(sync_mode, 1); // NORMAL
        Ok(())
    }

    #[tokio::test]
    async fn instance_crud_overrides_playtime_and_cascade_delete() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        let mut inst = sample_instance("inst-1", "Fabric Pack", "/tmp/inst-1");
        inst.linked_project_id = Some("pack123".to_string());
        inst.linked_version_id = Some("ver456".to_string());
        inst.icon_path = Some("/tmp/icon.png".to_string());
        db.insert_instance(&inst).await?;

        let fetched = db.get_instance("inst-1").await?.expect("instance exists");
        assert_eq!(fetched.name, "Fabric Pack");
        assert_eq!(fetched.linked_project_id.as_deref(), Some("pack123"));
        assert_eq!(fetched.linked_version_id.as_deref(), Some("ver456"));
        assert_eq!(fetched.icon_path.as_deref(), Some("/tmp/icon.png"));
        assert_eq!(db.list_instances().await?.len(), 1);

        let overrides = InstanceOverrides {
            override_java_path: Some("/usr/bin/java21".to_string()),
            override_max_memory_mb: Some(6144),
            override_jvm_args: Some(r#"["-XX:+UseZGC"]"#.to_string()),
            hook_pre_launch: Some("echo pre".to_string()),
            hook_wrapper: Some("gamemoderun".to_string()),
            hook_post_exit: Some("echo post".to_string()),
        };
        db.update_instance_overrides("inst-1", &overrides).await?;
        db.record_playtime("inst-1", 120, Some("2026-01-01 12:00:00"))
            .await?;
        db.record_playtime("inst-1", 30, None).await?;

        let updated = db.get_instance("inst-1").await?.expect("instance exists");
        assert_eq!(
            updated.override_java_path.as_deref(),
            Some("/usr/bin/java21")
        );
        assert_eq!(updated.override_max_memory_mb, Some(6144));
        assert_eq!(
            updated.override_jvm_args.as_deref(),
            Some(r#"["-XX:+UseZGC"]"#)
        );
        assert_eq!(updated.hook_pre_launch.as_deref(), Some("echo pre"));
        assert_eq!(updated.hook_wrapper.as_deref(), Some("gamemoderun"));
        assert_eq!(updated.hook_post_exit.as_deref(), Some("echo post"));
        assert_eq!(updated.playtime_seconds, Some(150));
        assert!(updated.last_played_at.is_some());

        let project = InstanceProject {
            id: 0,
            instance_id: "inst-1".to_string(),
            modrinth_project_id: "AANobbMI".to_string(),
            modrinth_version_id: "v1".to_string(),
            project_type: "mod".to_string(),
            file_name: "sodium.jar".to_string(),
            enabled: true,
            rel_path: Some("mods/sodium.jar".to_string()),
            sha1: Some("deadbeef".to_string()),
            sha512: Some("cafebabe".to_string()),
            file_size: Some(12345),
            is_dependency: false,
            installed_at: None,
        };
        db.upsert_instance_project(&project).await?;
        db.insert_process(&ProcessRecord {
            pid: 4242,
            instance_id: "inst-1".to_string(),
            start_time: 1_700_000_000,
            executable: "java".to_string(),
        })
        .await?;

        db.delete_instance("inst-1").await?;
        assert!(db.get_instance("inst-1").await?.is_none());
        assert!(db.list_instance_projects("inst-1").await?.is_empty());
        assert!(db.list_processes().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn instance_project_crud_and_upsert_on_file_name() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        db.insert_instance(&sample_instance("inst-1", "Main", "/tmp/main"))
            .await?;

        let mut project = InstanceProject {
            id: 0,
            instance_id: "inst-1".to_string(),
            modrinth_project_id: "P7dR8mSH".to_string(),
            modrinth_version_id: "v1".to_string(),
            project_type: "mod".to_string(),
            file_name: "fabric-api.jar".to_string(),
            enabled: true,
            rel_path: Some("mods/fabric-api.jar".to_string()),
            sha1: Some("aaa".to_string()),
            sha512: Some("bbb".to_string()),
            file_size: Some(100),
            is_dependency: true,
            installed_at: None,
        };
        let row_id = db.upsert_instance_project(&project).await?;

        // Upserting the same (instance_id, file_name) updates in place.
        project.modrinth_version_id = "v2".to_string();
        project.sha1 = Some("ccc".to_string());
        project.file_size = Some(200);
        let row_id_2 = db.upsert_instance_project(&project).await?;
        assert_eq!(row_id, row_id_2);

        let items = db.list_instance_projects("inst-1").await?;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].modrinth_version_id, "v2");
        assert_eq!(items[0].sha1.as_deref(), Some("ccc"));
        assert_eq!(items[0].file_size, Some(200));
        assert!(items[0].is_dependency);
        assert!(items[0].enabled);

        db.set_project_enabled(row_id, false).await?;
        let items = db.list_instance_projects("inst-1").await?;
        assert!(!items[0].enabled);

        db.remove_instance_project(row_id).await?;
        assert!(db.list_instance_projects("inst-1").await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn minecraft_users_partial_unique_active_index_and_redacted_debug() -> Result<()> {
        let db = Database::connect_in_memory().await?;

        let u1 = MinecraftUser {
            uuid: "uuid-1".to_string(),
            active: false,
            username: "Alice".to_string(),
            access_token: "super-secret-access-1".to_string(),
            refresh_token: "super-secret-refresh-1".to_string(),
            expires: 2_000_000_000,
        };
        let u2 = MinecraftUser {
            uuid: "uuid-2".to_string(),
            active: false,
            username: "Bob".to_string(),
            access_token: "super-secret-access-2".to_string(),
            refresh_token: "super-secret-refresh-2".to_string(),
            expires: 2_000_000_000,
        };
        let u3 = MinecraftUser {
            uuid: "uuid-3".to_string(),
            active: true,
            username: "Charlie".to_string(),
            access_token: "super-secret-access-3".to_string(),
            refresh_token: "super-secret-refresh-3".to_string(),
            expires: 2_000_000_000,
        };

        // Custom Debug must redact tokens.
        let dbg = format!("{u1:?}");
        assert!(!dbg.contains("super-secret-access-1"));
        assert!(!dbg.contains("super-secret-refresh-1"));
        assert!(dbg.contains("[REDACTED]"));

        // Multiple inactive accounts are allowed.
        db.upsert_minecraft_user(&u1).await?;
        db.upsert_minecraft_user(&u2).await?;
        db.upsert_minecraft_user(&u3).await?;

        assert_eq!(db.list_minecraft_users().await?.len(), 3);
        assert_eq!(
            db.get_active_minecraft_user().await?.map(|u| u.uuid),
            Some("uuid-3".to_string())
        );

        // Raw SQL trying to create a second active=1 row must violate the partial unique index.
        let err = sqlx::query("UPDATE minecraft_users SET active = 1 WHERE uuid = 'uuid-1'")
            .execute(&db.pool)
            .await;
        assert!(err.is_err());

        // Switching active account via helper works atomically.
        db.set_active_minecraft_user("uuid-1").await?;
        assert_eq!(
            db.get_active_minecraft_user().await?.map(|u| u.uuid),
            Some("uuid-1".to_string())
        );

        // Upserting another active=true account switches cleanly.
        let mut u2_active = u2.clone();
        u2_active.active = true;
        db.upsert_minecraft_user(&u2_active).await?;
        assert_eq!(
            db.get_active_minecraft_user().await?.map(|u| u.uuid),
            Some("uuid-2".to_string())
        );

        db.delete_minecraft_user("uuid-2").await?;
        assert!(db.get_active_minecraft_user().await?.is_none());
        assert_eq!(db.list_minecraft_users().await?.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn java_versions_and_processes_crud() -> Result<()> {
        let db = Database::connect_in_memory().await?;

        let j21 = JavaVersionRecord {
            major_version: 21,
            full_version: "21.0.5".to_string(),
            architecture: "x86_64".to_string(),
            path: "C:/java/21/bin/java.exe".to_string(),
            source: "detected".to_string(),
        };
        let j17 = JavaVersionRecord {
            major_version: 17,
            full_version: "17.0.13".to_string(),
            architecture: "x86_64".to_string(),
            path: "C:/java/17/bin/java.exe".to_string(),
            source: "azul_zulu".to_string(),
        };
        db.upsert_java_version(&j21).await?;
        db.upsert_java_version(&j17).await?;
        assert_eq!(db.get_java_version(21).await?, Some(j21));
        assert_eq!(db.list_java_versions().await?.len(), 2);
        db.delete_java_version(17).await?;
        assert_eq!(db.list_java_versions().await?.len(), 1);
        assert!(db.get_java_version(17).await?.is_none());

        db.insert_instance(&sample_instance("inst-p", "Proc", "/tmp/proc"))
            .await?;
        let proc_rec = ProcessRecord {
            pid: 9001,
            instance_id: "inst-p".to_string(),
            start_time: 1_700_000_123,
            executable: "java.exe".to_string(),
        };
        db.insert_process(&proc_rec).await?;
        assert_eq!(db.list_processes().await?, vec![proc_rec]);
        db.remove_process(9001).await?;
        assert!(db.list_processes().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn cache_ttl_hit_overwrite_and_expiry() -> Result<()> {
        let db = Database::connect_in_memory().await?;

        assert!(
            db.get_cache("catalog", "meta_minecraft", 1000)
                .await?
                .is_none()
        );

        db.set_cache("catalog", "meta_minecraft", r#"{"v":1}"#, 1900)
            .await?;
        assert_eq!(
            db.get_cache("catalog", "meta_minecraft", 1000)
                .await?
                .as_deref(),
            Some(r#"{"v":1}"#)
        );
        // Exact boundary (now_ts == expires_at) and past expiry are misses.
        assert!(
            db.get_cache("catalog", "meta_minecraft", 1900)
                .await?
                .is_none()
        );
        assert!(
            db.get_cache("catalog", "meta_minecraft", 2000)
                .await?
                .is_none()
        );

        // Overwriting refreshes payload and TTL without affecting other keys.
        db.set_cache("catalog", "meta_loader_fabric", r#"{"l":"fabric"}"#, 2500)
            .await?;
        db.set_cache("catalog", "meta_minecraft", r#"{"v":2}"#, 2900)
            .await?;
        assert_eq!(
            db.get_cache("catalog", "meta_minecraft", 2000)
                .await?
                .as_deref(),
            Some(r#"{"v":2}"#)
        );
        assert_eq!(
            db.get_cache("catalog", "meta_loader_fabric", 2000)
                .await?
                .as_deref(),
            Some(r#"{"l":"fabric"}"#)
        );
        Ok(())
    }

    #[tokio::test]
    async fn update_instance_version_updates_row_and_bails_when_missing() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        db.insert_instance(&sample_instance("inst-v", "Ver Test", "/tmp/ver"))
            .await?;

        db.update_instance_version("inst-v", "1.21.5", "quilt", Some("0.28.0"))
            .await?;
        let updated = db.get_instance("inst-v").await?.expect("instance exists");
        assert_eq!(updated.mc_version, "1.21.5");
        assert_eq!(updated.loader, "quilt");
        assert_eq!(updated.loader_version.as_deref(), Some("0.28.0"));

        db.update_instance_version("inst-v", "26.4.1", "vanilla", None)
            .await?;
        let updated = db.get_instance("inst-v").await?.expect("instance exists");
        assert_eq!(updated.mc_version, "26.4.1");
        assert_eq!(updated.loader, "vanilla");
        assert!(updated.loader_version.is_none());

        let err = db
            .update_instance_version("missing-id", "1.21.4", "fabric", Some("0.16.9"))
            .await;
        assert!(err.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn clear_stale_processes_deletes_all_rows_and_returns_count() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        db.insert_instance(&sample_instance("inst-1", "One", "/tmp/1"))
            .await?;
        db.insert_instance(&sample_instance("inst-2", "Two", "/tmp/2"))
            .await?;

        assert_eq!(db.clear_stale_processes().await?, 0);

        db.insert_process(&ProcessRecord {
            pid: 1001,
            instance_id: "inst-1".to_string(),
            start_time: 1_700_000_001,
            executable: "java.exe".to_string(),
        })
        .await?;
        db.insert_process(&ProcessRecord {
            pid: 1002,
            instance_id: "inst-2".to_string(),
            start_time: 1_700_000_002,
            executable: "java.exe".to_string(),
        })
        .await?;

        assert_eq!(db.clear_stale_processes().await?, 2);
        assert!(db.list_processes().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn prune_expired_cache_deletes_only_expired_rows() -> Result<()> {
        let db = Database::connect_in_memory().await?;

        db.set_cache("old", "catalog", "{}", 999).await?;
        db.set_cache("boundary", "catalog", "{}", 1000).await?;
        db.set_cache("fresh", "catalog", "{}", 1001).await?;

        assert_eq!(db.prune_expired_cache(1000).await?, 2);
        assert!(db.get_cache("old", "catalog", 0).await?.is_none());
        assert!(db.get_cache("boundary", "catalog", 0).await?.is_none());
        assert_eq!(
            db.get_cache("fresh", "catalog", 1000).await?.as_deref(),
            Some("{}")
        );
        assert_eq!(db.prune_expired_cache(1000).await?, 0);
        Ok(())
    }

    #[tokio::test]
    async fn rename_instance_trims_validates_and_checks_existence() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        db.insert_instance(&sample_instance("inst-r", "Old Name", "/tmp/r"))
            .await?;

        db.rename_instance("inst-r", "  New Name  ").await?;
        assert_eq!(
            db.get_instance("inst-r").await?.expect("exists").name,
            "New Name"
        );

        assert!(db.rename_instance("inst-r", "   ").await.is_err());
        assert!(db.rename_instance("missing", "Valid").await.is_err());
        assert_eq!(
            db.get_instance("inst-r").await?.expect("exists").name,
            "New Name"
        );
        Ok(())
    }

    #[tokio::test]
    async fn update_instance_icon_sets_clears_and_checks_existence() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        db.insert_instance(&sample_instance("inst-i", "Icon Test", "/tmp/i"))
            .await?;

        db.update_instance_icon("inst-i", Some("/tmp/new-icon.png"))
            .await?;
        assert_eq!(
            db.get_instance("inst-i")
                .await?
                .expect("exists")
                .icon_path
                .as_deref(),
            Some("/tmp/new-icon.png")
        );

        db.update_instance_icon("inst-i", None).await?;
        assert!(
            db.get_instance("inst-i")
                .await?
                .expect("exists")
                .icon_path
                .is_none()
        );

        assert!(
            db.update_instance_icon("missing", Some("/tmp/x.png"))
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn clear_cache_removes_all_rows_and_returns_count() -> Result<()> {
        let db = Database::connect_in_memory().await?;
        assert_eq!(db.clear_cache().await?, 0);

        db.set_cache("k1", "meta", "{}", 100).await?;
        db.set_cache("k2", "meta", "{}", 9_999_999).await?;

        assert_eq!(db.clear_cache().await?, 2);
        assert!(db.get_cache("k1", "meta", 0).await?.is_none());
        assert!(db.get_cache("k2", "meta", 0).await?.is_none());
        assert_eq!(db.clear_cache().await?, 0);
        Ok(())
    }
}
