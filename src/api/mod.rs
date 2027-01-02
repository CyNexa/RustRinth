//! Modrinth v2 REST API client, rate limiting, dependency resolution, and models.
//!
//! Modrinth API etiquette requires a descriptive `User-Agent` header identifying
//! the application and a contact/repo URL. We set it once on the shared `reqwest::Client`.
//!
//! Like `Database`, `reqwest::Client` and our token-bucket limiter use internal `Arc`
//! handles, so cloning `ModrinthClient` is cheap and shares both the connection pool
//! and rate-limit budget.

pub mod meta;
pub mod models;

pub use models::*;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use reqwest::Client;
use reqwest::header::{HeaderValue, RETRY_AFTER};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// Base URL for the public Modrinth v2 REST API.
pub const MODRINTH_API_BASE: &str = "https://api.modrinth.com/v2";

/// Descriptive User-Agent header required by Modrinth API guidelines.
pub const USER_AGENT: &str = concat!(
    "rustrinth/",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);

/// Header carrying JSON download context metadata to Modrinth CDN/API.
pub const DOWNLOAD_META_HEADER: &str = "modrinth-download-meta";

/// Maximum allowed size for project icon downloads (2 MiB).
pub const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;

/// Local token-bucket rate limiter settings matching Modrinth App (120 RPM + 50 burst).
const RATE_LIMIT_REFILL_PER_SEC: f64 = 120.0 / 60.0;
const RATE_LIMIT_BURST: f64 = 50.0;
const MAX_RATE_LIMIT_RETRIES: usize = 3;
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(2);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// Typed errors returned by [`ModrinthClient`].
#[derive(Debug, Error)]
pub enum ApiError {
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Modrinth API returned HTTP {status} for {url}")]
    UnexpectedStatus {
        status: reqwest::StatusCode,
        url: String,
    },

    #[error("Rate limited by Modrinth API for {url}; retry after {retry_after:?}")]
    RateLimited { retry_after: Duration, url: String },

    #[error("Invalid header value: {0}")]
    InvalidHeader(String),

    #[error("Icon exceeded maximum allowed size of {max_bytes} bytes: {url}")]
    IconTooLarge { max_bytes: usize, url: String },

    #[error("JSON serialization/deserialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Builds a `HeaderValue` for the `modrinth-download-meta` request header.
pub fn download_meta_header(meta: &DownloadMeta) -> Result<HeaderValue, ApiError> {
    let encoded = meta.to_header_value()?;
    HeaderValue::from_str(&encoded).map_err(|err| ApiError::InvalidHeader(err.to_string()))
}

/// Parses an HTTP `Retry-After` header value (integer seconds or RFC 2822 HTTP-date).
pub fn parse_retry_after(value: &str, now: DateTime<Utc>) -> Option<Duration> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(seconds) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }

    if let Ok(retry_at) = DateTime::parse_from_rfc2822(trimmed) {
        let delta = retry_at.with_timezone(&Utc).signed_duration_since(now);
        return if delta <= chrono::TimeDelta::zero() {
            Some(Duration::ZERO)
        } else {
            delta.to_std().ok()
        };
    }

    None
}

#[derive(Debug)]
struct TokenBucketState {
    tokens: f64,
    last_refill: Instant,
}

/// Async token-bucket rate limiter (default: 120 RPM sustained, 50 burst).
#[derive(Clone, Debug)]
struct TokenBucket {
    capacity: f64,
    refill_per_sec: f64,
    state: Arc<Mutex<TokenBucketState>>,
}

impl TokenBucket {
    fn new(capacity: f64, refill_per_sec: f64) -> Self {
        Self {
            capacity,
            refill_per_sec,
            state: Arc::new(Mutex::new(TokenBucketState {
                tokens: capacity,
                last_refill: Instant::now(),
            })),
        }
    }

    fn try_take_at(
        state: &mut TokenBucketState,
        capacity: f64,
        refill_per_sec: f64,
        now: Instant,
    ) -> Result<(), Duration> {
        let elapsed = now.saturating_duration_since(state.last_refill);
        if !elapsed.is_zero() {
            state.tokens = (state.tokens + elapsed.as_secs_f64() * refill_per_sec).min(capacity);
            state.last_refill = now;
        }

        if state.tokens >= 1.0 {
            state.tokens -= 1.0;
            Ok(())
        } else if refill_per_sec <= 0.0 {
            Err(DEFAULT_RETRY_AFTER)
        } else {
            let needed = 1.0 - state.tokens;
            Err(Duration::from_secs_f64(
                (needed / refill_per_sec).max(0.001),
            ))
        }
    }

    async fn acquire(&self) {
        loop {
            let wait = {
                let mut guard = self.state.lock().await;
                match Self::try_take_at(
                    &mut guard,
                    self.capacity,
                    self.refill_per_sec,
                    Instant::now(),
                ) {
                    Ok(()) => return,
                    Err(wait) => wait,
                }
            };
            tokio::time::sleep(wait).await;
        }
    }
}

/// Async client for the Modrinth v2 REST API.
#[derive(Clone, Debug)]
pub struct ModrinthClient {
    http: Client,
    base_url: String,
    rate_limiter: TokenBucket,
}

impl ModrinthClient {
    /// Creates a new client configured with the project `User-Agent` and local rate limiter.
    pub fn new() -> Result<Self, ApiError> {
        let http = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            http,
            base_url: MODRINTH_API_BASE.to_string(),
            rate_limiter: TokenBucket::new(RATE_LIMIT_BURST, RATE_LIMIT_REFILL_PER_SEC),
        })
    }

    #[cfg(test)]
    pub fn with_base_url_and_rate(
        base_url: String,
        capacity: f64,
        refill_per_sec: f64,
    ) -> Result<Self, ApiError> {
        let http = Client::builder().user_agent(USER_AGENT).build()?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            rate_limiter: TokenBucket::new(capacity, refill_per_sec),
        })
    }

    /// Returns a reference to the underlying pooled `reqwest::Client`.
    pub fn http_client(&self) -> &Client {
        &self.http
    }

    async fn send_with_retry<F>(&self, url: &str, build: F) -> Result<reqwest::Response, ApiError>
    where
        F: Fn(&Client) -> reqwest::RequestBuilder,
    {
        for attempt in 0..=MAX_RATE_LIMIT_RETRIES {
            self.rate_limiter.acquire().await;
            let response = build(&self.http).send().await?;

            if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                let retry_after = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| parse_retry_after(v, Utc::now()))
                    .unwrap_or(DEFAULT_RETRY_AFTER)
                    .min(MAX_RETRY_AFTER);

                if attempt < MAX_RATE_LIMIT_RETRIES {
                    tracing::warn!(
                        url = %url,
                        attempt = attempt + 1,
                        ?retry_after,
                        "Modrinth API returned 429; waiting before retry"
                    );
                    tokio::time::sleep(retry_after).await;
                    continue;
                }

                return Err(ApiError::RateLimited {
                    retry_after,
                    url: url.to_string(),
                });
            }

            if !response.status().is_success() {
                return Err(ApiError::UnexpectedStatus {
                    status: response.status(),
                    url: url.to_string(),
                });
            }

            return Ok(response);
        }

        Err(ApiError::RateLimited {
            retry_after: DEFAULT_RETRY_AFTER,
            url: url.to_string(),
        })
    }

    /// Searches Modrinth projects with optional project type, loader, version, and pagination.
    #[cfg(test)]
    pub async fn search_projects_filtered(
        &self,
        query: &str,
        project_type: Option<ProjectType>,
        loader: Option<Loader>,
        game_version: Option<&str>,
        offset: u32,
        limit: u32,
    ) -> Result<SearchResponse, ApiError> {
        self.search_projects_with_options(
            query,
            project_type,
            loader,
            game_version,
            None,
            SearchSort::Relevance,
            offset,
            limit,
        )
        .await
    }

    /// Searches Modrinth projects with optional project type, loader, version, category,
    /// sort index, and pagination.
    #[allow(clippy::too_many_arguments)]
    pub async fn search_projects_with_options(
        &self,
        query: &str,
        project_type: Option<ProjectType>,
        loader: Option<Loader>,
        game_version: Option<&str>,
        category: Option<&str>,
        sort: SearchSort,
        offset: u32,
        limit: u32,
    ) -> Result<SearchResponse, ApiError> {
        let url = format!("{}/search", self.base_url);
        let mut facets: Vec<Vec<String>> = Vec::new();

        if let Some(pt) = project_type.and_then(|p| p.as_facet_value()) {
            facets.push(vec![format!("project_type:{pt}")]);
        }
        if let Some(ldr) = loader.filter(|l| *l != Loader::Vanilla) {
            facets.push(vec![format!("categories:{}", ldr.as_str())]);
        }
        if let Some(gv) = game_version.map(str::trim).filter(|s| !s.is_empty()) {
            facets.push(vec![format!("versions:{gv}")]);
        }
        if let Some(cat) = category.map(str::trim).filter(|s| !s.is_empty()) {
            facets.push(vec![format!("categories:{cat}")]);
        }

        let clamped_limit = limit.clamp(1, 100);
        let mut params: Vec<(&str, String)> = vec![
            ("query", query.to_string()),
            ("index", sort.as_api_index().to_string()),
            ("offset", offset.to_string()),
            ("limit", clamped_limit.to_string()),
        ];
        if !facets.is_empty() {
            params.push(("facets", serde_json::to_string(&facets)?));
        }

        let response = self
            .send_with_retry(&url, |http| http.get(&url).query(&params))
            .await?;
        let parsed = response.json::<SearchResponse>().await?;
        Ok(parsed)
    }

    /// Fetches full metadata for a single project via `GET /v2/project/{id_or_slug}`.
    pub async fn get_project(&self, id_or_slug: &str) -> Result<ProjectDetail, ApiError> {
        let url = format!("{}/project/{id_or_slug}", self.base_url);
        let response = self.send_with_retry(&url, |http| http.get(&url)).await?;
        let detail = response.json::<ProjectDetail>().await?;
        Ok(detail)
    }

    /// Looks up display information for a batch of installed projects.
    pub async fn get_installed_projects(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, InstalledProject>, ApiError> {
        #[derive(serde::Deserialize)]
        struct ProjectEntry {
            id: String,
            title: String,
            icon_url: Option<String>,
            team: String,
        }
        #[derive(serde::Deserialize)]
        struct Member {
            team_id: String,
            role: String,
            user: ProjectCreator,
        }

        let projects = self.get_batch::<ProjectEntry>("projects", ids).await?;
        let mut team_ids: Vec<_> = projects
            .iter()
            .map(|project| project.team.clone())
            .collect();
        team_ids.sort_unstable();
        team_ids.dedup();
        let mut creators = HashMap::new();
        match self.get_batch::<Vec<Member>>("teams", &team_ids).await {
            Ok(teams) => {
                for team in teams {
                    let creator = team.into_iter().min_by_key(|member| {
                        if member.role.eq_ignore_ascii_case("owner") {
                            0
                        } else if member.role.eq_ignore_ascii_case("project lead") {
                            1
                        } else {
                            2
                        }
                    });
                    if let Some(member) = creator {
                        creators.insert(member.team_id, member.user);
                    }
                }
            }
            Err(err) => tracing::debug!(%err, "Could not load Modrinth project creators"),
        }
        Ok(projects
            .into_iter()
            .map(|project| {
                let creator = creators.get(&project.team).cloned();
                (
                    project.id,
                    InstalledProject {
                        title: project.title,
                        icon_url: project.icon_url,
                        creator,
                    },
                )
            })
            .collect())
    }

    pub async fn get_installed_version_numbers(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, String>, ApiError> {
        #[derive(serde::Deserialize)]
        struct VersionEntry {
            id: String,
            version_number: String,
        }
        let versions = self.get_batch::<VersionEntry>("versions", ids).await?;
        Ok(versions
            .into_iter()
            .map(|version| (version.id, version.version_number))
            .collect())
    }

    async fn get_batch<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        ids: &[String],
    ) -> Result<Vec<T>, ApiError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{}/{endpoint}", self.base_url);
        let ids = serde_json::to_string(ids)?;
        let response = self
            .send_with_retry(&url, |http| http.get(&url).query(&[("ids", &ids)]))
            .await?;
        Ok(response.json::<Vec<T>>().await?)
    }

    /// Lists published versions filtered by optional loaders and game versions.
    pub async fn get_project_versions_filtered(
        &self,
        project_id: &str,
        loaders: &[String],
        game_versions: &[String],
    ) -> Result<Vec<ProjectVersion>, ApiError> {
        let url = format!("{}/project/{project_id}/version", self.base_url);
        let mut params: Vec<(&str, String)> = Vec::new();
        if !loaders.is_empty() {
            params.push(("loaders", serde_json::to_string(loaders)?));
        }
        if !game_versions.is_empty() {
            params.push(("game_versions", serde_json::to_string(game_versions)?));
        }
        let response = self
            .send_with_retry(&url, |http| {
                let req = http.get(&url);
                if params.is_empty() {
                    req
                } else {
                    req.query(&params)
                }
            })
            .await?;
        let versions = response.json::<Vec<ProjectVersion>>().await?;
        Ok(versions)
    }

    /// Fetches a single version entry via `GET /v2/version/{version_id}`.
    pub async fn get_version(&self, version_id: &str) -> Result<ProjectVersion, ApiError> {
        let url = format!("{}/version/{version_id}", self.base_url);
        let response = self.send_with_retry(&url, |http| http.get(&url)).await?;
        let version = response.json::<ProjectVersion>().await?;
        Ok(version)
    }

    /// Checks for newer compatible versions for SHA-1 hashes via `POST /v2/version_files/update`.
    pub async fn check_updates_from_hashes(
        &self,
        sha1s: &[String],
        loaders: &[String],
        game_versions: &[String],
    ) -> Result<HashMap<String, ProjectVersion>, ApiError> {
        if sha1s.is_empty() {
            return Ok(HashMap::new());
        }
        let url = format!("{}/version_files/update", self.base_url);
        let payload = HashUpdateRequest {
            hashes: sha1s.to_vec(),
            algorithm: "sha1".to_string(),
            loaders: loaders.to_vec(),
            game_versions: game_versions.to_vec(),
        };
        let response = self
            .send_with_retry(&url, |http| http.post(&url).json(&payload))
            .await?;
        let map = response.json::<HashMap<String, ProjectVersion>>().await?;
        Ok(map)
    }

    /// Resolves all transitive `required` dependencies of `root_version` via BFS.
    ///
    /// Uses `HashSet` cycle guards on both project IDs and version IDs to safely handle
    /// diamond dependency graphs and circular references, while skipping anything in
    /// `already_installed`.
    pub async fn resolve_required_dependencies(
        &self,
        root_version: &ProjectVersion,
        loader: Loader,
        game_version: &str,
        already_installed: &HashSet<String>,
    ) -> Result<Vec<ProjectVersion>, ApiError> {
        let mut visited_projects: HashSet<String> = already_installed.clone();
        visited_projects.insert(root_version.project_id.clone());

        let mut visited_versions: HashSet<String> = HashSet::new();
        visited_versions.insert(root_version.id.clone());

        let mut queue: VecDeque<ProjectVersion> = VecDeque::new();
        queue.push_back(root_version.clone());

        let mut resolved: Vec<ProjectVersion> = Vec::new();
        let loaders = if loader == Loader::Vanilla {
            Vec::new()
        } else {
            vec![loader.as_str().to_string()]
        };
        let game_versions = if game_version.trim().is_empty() {
            Vec::new()
        } else {
            vec![game_version.trim().to_string()]
        };

        while let Some(current) = queue.pop_front() {
            for dep in &current.dependencies {
                if !dep.is_required() {
                    continue;
                }

                if let Some(proj_id) = &dep.project_id
                    && visited_projects.contains(proj_id)
                {
                    continue;
                }

                let fetched = if let Some(ver_id) = &dep.version_id {
                    if !visited_versions.insert(ver_id.clone()) {
                        continue;
                    }
                    let ver = self.get_version(ver_id).await?;
                    if !visited_projects.insert(ver.project_id.clone()) {
                        continue;
                    }
                    Some(ver)
                } else if let Some(proj_id) = &dep.project_id {
                    if !visited_projects.insert(proj_id.clone()) {
                        continue;
                    }
                    let candidates = self
                        .get_project_versions_filtered(proj_id, &loaders, &game_versions)
                        .await?;
                    let picked = candidates
                        .iter()
                        .find(|v| v.version_type.eq_ignore_ascii_case("release"))
                        .or_else(|| candidates.first())
                        .cloned();
                    match picked {
                        Some(ver) if visited_versions.insert(ver.id.clone()) => Some(ver),
                        _ => None,
                    }
                } else {
                    None
                };

                if let Some(ver) = fetched {
                    queue.push_back(ver.clone());
                    resolved.push(ver);
                }
            }
        }

        Ok(resolved)
    }

    /// Downloads a project icon enforcing a hard 2 MiB size cap.
    pub async fn fetch_icon_bytes(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let response = self.send_with_retry(url, |http| http.get(url)).await?;

        if let Some(len) = response.content_length()
            && len > MAX_ICON_BYTES as u64
        {
            return Err(ApiError::IconTooLarge {
                max_bytes: MAX_ICON_BYTES,
                url: url.to_string(),
            });
        }

        let initial_cap = response
            .content_length()
            .map(|l| l.min(MAX_ICON_BYTES as u64) as usize)
            .unwrap_or(0);
        let mut buf = Vec::with_capacity(initial_cap);
        let mut stream = response.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if buf.len().saturating_add(chunk.len()) > MAX_ICON_BYTES {
                return Err(ApiError::IconTooLarge {
                    max_bytes: MAX_ICON_BYTES,
                    url: url.to_string(),
                });
            }
            buf.extend_from_slice(&chunk);
        }

        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    type StubRoute = (u16, Vec<(&'static str, String)>, String);

    async fn spawn_stub_server(
        routes: HashMap<String, StubRoute>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut req_buf = vec![0u8; 8192];
                let n = match socket.read(&mut req_buf).await {
                    Ok(n) if n > 0 => n,
                    _ => continue,
                };
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let path_no_query = path.split('?').next().unwrap_or(path);

                let (status, headers, body) = routes
                    .get(path)
                    .or_else(|| routes.get(path_no_query))
                    .cloned()
                    .unwrap_or_else(|| (404, vec![], "{}".to_string()));

                let reason = match status {
                    200 => "OK",
                    429 => "Too Many Requests",
                    _ => "Not Found",
                };
                let mut resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (k, v) in headers {
                    resp.push_str(&format!("{k}: {v}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(&body);
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn deserializes_search_response_json() {
        let sample = r#"{
            "hits": [
                {
                    "project_id": "AANobbMI",
                    "slug": "sodium",
                    "title": "Sodium",
                    "description": "A modern rendering engine for Minecraft.",
                    "author": "jellysquid3",
                    "downloads": 50000000,
                    "follows": 45000,
                    "icon_url": "https://cdn.modrinth.com/data/AANobbMI/icon.png",
                    "project_type": "mod",
                    "categories": ["optimization", "fabric"],
                    "versions": ["1.21.4", "1.21.3"],
                    "unexpected_future_field": true
                }
            ],
            "offset": 0,
            "limit": 20,
            "total_hits": 1
        }"#;

        let parsed: SearchResponse =
            serde_json::from_str(sample).expect("sample search JSON should deserialize");

        assert_eq!(parsed.total_hits, 1);
        assert_eq!(parsed.hits.len(), 1);
        assert_eq!(parsed.hits[0].title, "Sodium");
        assert_eq!(parsed.hits[0].slug, "sodium");
        assert_eq!(parsed.hits[0].downloads, 50_000_000);
    }

    #[tokio::test]
    async fn installed_metadata_batches_projects_creators_and_versions() {
        let path = "/projects?ids=%5B%22AANobbMI%22%2C%22P7dR8mSH%22%2C%22missing%22%5D";
        let icon = "https://cdn.modrinth.com/data/AANobbMI/icon.png";
        let response = serde_json::json!([
            { "id": "P7dR8mSH", "title": "Fabric API", "team": "fabric", "icon_url": null },
            { "id": "AANobbMI", "title": "Sodium", "team": "sodium", "icon_url": icon }
        ]);
        let avatar = "https://cdn.modrinth.com/user/creator/avatar.png";
        let members = serde_json::json!([
            [
                { "team_id": "sodium", "role": "Maintainer", "user": { "username": "helper" } },
                { "team_id": "sodium", "role": "Project Lead", "user": { "username": "lead", "avatar_url": avatar } }
            ],
            [
                { "team_id": "fabric", "role": "Member", "user": { "username": "member" } },
                { "team_id": "fabric", "role": "Owner", "user": { "username": "owner" } }
            ]
        ]);
        let (base_url, server) = spawn_stub_server(HashMap::from([
            (path.to_owned(), (200, vec![], response.to_string())),
            (
                "/teams?ids=%5B%22fabric%22%2C%22sodium%22%5D".to_owned(),
                (200, vec![], members.to_string()),
            ),
            (
                "/versions?ids=%5B%22installed%22%5D".to_owned(),
                (
                    200,
                    vec![],
                    r#"[{"id":"installed","version_number":"1.2.3"}]"#.to_owned(),
                ),
            ),
        ]))
        .await;
        let client = ModrinthClient::with_base_url_and_rate(base_url, 100.0, 1000.0).unwrap();
        let ids = ["AANobbMI", "P7dR8mSH", "missing"].map(str::to_owned);
        let projects = client.get_installed_projects(&ids).await.unwrap();
        let versions = client
            .get_installed_version_numbers(&["installed".to_owned()])
            .await
            .unwrap();

        assert_eq!(projects["AANobbMI"].title, "Sodium");
        assert_eq!(projects["AANobbMI"].icon_url.as_deref(), Some(icon));
        let creator = projects["AANobbMI"].creator.as_ref().unwrap();
        assert_eq!(creator.username, "lead");
        assert_eq!(creator.avatar_url.as_deref(), Some(avatar));
        assert_eq!(
            projects["P7dR8mSH"].creator.as_ref().unwrap().username,
            "owner"
        );
        assert!(!projects.contains_key("missing"));
        assert_eq!(versions["installed"], "1.2.3");
        server.abort();
    }

    #[test]
    fn deserializes_project_detail_and_versions_with_deps_and_hashes() {
        let detail_json = r#"{
            "id": "AANobbMI",
            "slug": "sodium",
            "project_type": "mod",
            "team": "team1",
            "title": "Sodium",
            "description": "Rendering engine",
            "body": "Long description",
            "categories": ["optimization"],
            "loaders": ["fabric"],
            "game_versions": ["1.21.4"],
            "downloads": 50000000,
            "followers": 45000,
            "license": { "id": "LGPL-3.0", "name": "LGPL-3.0", "url": null },
            "gallery": [{ "url": "https://cdn.modrinth.com/img.png", "featured": true }]
        }"#;
        let detail: ProjectDetail = serde_json::from_str(detail_json).unwrap();
        assert_eq!(detail.id, "AANobbMI");
        assert_eq!(detail.license.unwrap().id, "LGPL-3.0");
        assert!(detail.gallery[0].featured);

        let sample = r#"[
            {
                "id": "v1234567",
                "project_id": "AANobbMI",
                "name": "Sodium 0.6.0",
                "version_number": "mc1.21.4-0.6.0",
                "version_type": "release",
                "game_versions": ["1.21.4"],
                "loaders": ["fabric"],
                "date_published": "2024-12-03T12:00:00Z",
                "downloads": 123456,
                "dependencies": [
                    {
                        "version_id": null,
                        "project_id": "P7dR8mSH",
                        "file_name": null,
                        "dependency_type": "required"
                    }
                ],
                "files": [
                    {
                        "url": "https://cdn.modrinth.com/data/AANobbMI/versions/v1234567/sodium-fabric-0.6.0.jar",
                        "filename": "sodium-fabric-0.6.0.jar",
                        "primary": true,
                        "size": 1048576,
                        "hashes": {
                            "sha1": "0123456789abcdef0123456789abcdef01234567",
                            "sha512": "deadbeef"
                        }
                    }
                ]
            }
        ]"#;

        let versions: Vec<ProjectVersion> =
            serde_json::from_str(sample).expect("sample versions JSON should deserialize");

        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].dependencies.len(), 1);
        assert!(versions[0].dependencies[0].is_required());
        assert_eq!(
            versions[0].primary_file().unwrap().hashes.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
    }

    #[test]
    fn parses_retry_after_seconds_http_date_and_invalid() {
        let now = DateTime::parse_from_rfc2822("Sat, 26 Dec 2026 12:00:00 GMT")
            .unwrap()
            .with_timezone(&Utc);

        assert_eq!(parse_retry_after("12", now), Some(Duration::from_secs(12)));
        assert_eq!(parse_retry_after(" 0 ", now), Some(Duration::from_secs(0)));
        assert_eq!(
            parse_retry_after("Sat, 26 Dec 2026 12:00:15 GMT", now),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            parse_retry_after("Sat, 26 Dec 2026 11:59:00 GMT", now),
            Some(Duration::ZERO)
        );
        assert_eq!(parse_retry_after("not-a-date", now), None);
        assert_eq!(parse_retry_after("", now), None);
    }

    #[test]
    fn token_bucket_allows_burst_and_computes_wait() {
        let start = Instant::now();
        let mut state = TokenBucketState {
            tokens: RATE_LIMIT_BURST,
            last_refill: start,
        };

        for _ in 0..50 {
            assert!(
                TokenBucket::try_take_at(
                    &mut state,
                    RATE_LIMIT_BURST,
                    RATE_LIMIT_REFILL_PER_SEC,
                    start
                )
                .is_ok()
            );
        }

        let wait = TokenBucket::try_take_at(
            &mut state,
            RATE_LIMIT_BURST,
            RATE_LIMIT_REFILL_PER_SEC,
            start,
        )
        .expect_err("51st burst request should wait");
        assert!(wait >= Duration::from_millis(490) && wait <= Duration::from_millis(510));

        // After 500ms at 2 tokens/sec, 1 token should have refilled.
        assert!(
            TokenBucket::try_take_at(
                &mut state,
                RATE_LIMIT_BURST,
                RATE_LIMIT_REFILL_PER_SEC,
                start + Duration::from_millis(500)
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn resolve_required_dependencies_handles_diamond_and_cycle() {
        // Graph: root -> A, root -> B; A -> C (required), B -> C (required), C -> root (cycle), A -> skipped (already installed), B -> opt (optional)
        let ver_a = serde_json::json!({
            "id": "va",
            "project_id": "projA",
            "name": "A",
            "version_number": "1.0",
            "version_type": "release",
            "dependencies": [
                { "project_id": "projC", "dependency_type": "required" },
                { "project_id": "installedProj", "dependency_type": "required" }
            ],
            "files": []
        });
        let ver_b = serde_json::json!({
            "id": "vb",
            "project_id": "projB",
            "name": "B",
            "version_number": "1.0",
            "version_type": "release",
            "dependencies": [
                { "version_id": "vc", "project_id": "projC", "dependency_type": "required" },
                { "project_id": "projOpt", "dependency_type": "optional" }
            ],
            "files": []
        });
        let ver_c = serde_json::json!({
            "id": "vc",
            "project_id": "projC",
            "name": "C",
            "version_number": "1.0",
            "version_type": "release",
            "dependencies": [
                { "project_id": "projRoot", "dependency_type": "required" }
            ],
            "files": []
        });

        let mut routes = HashMap::new();
        routes.insert(
            "/project/projA/version".to_string(),
            (200, vec![], serde_json::json!([ver_a]).to_string()),
        );
        routes.insert(
            "/project/projB/version".to_string(),
            (200, vec![], serde_json::json!([ver_b]).to_string()),
        );
        routes.insert(
            "/project/projC/version".to_string(),
            (200, vec![], serde_json::json!([ver_c]).to_string()),
        );
        routes.insert("/version/vc".to_string(), (200, vec![], ver_c.to_string()));

        let (base_url, handle) = spawn_stub_server(routes).await;
        let client = ModrinthClient::with_base_url_and_rate(base_url, 100.0, 1000.0).unwrap();

        let root = ProjectVersion {
            id: "vroot".to_string(),
            project_id: "projRoot".to_string(),
            dependencies: vec![
                VersionDependency {
                    project_id: Some("projA".to_string()),
                    dependency_type: "required".to_string(),
                    ..Default::default()
                },
                VersionDependency {
                    project_id: Some("projB".to_string()),
                    dependency_type: "required".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let installed = HashSet::from(["installedProj".to_string()]);
        let resolved = client
            .resolve_required_dependencies(&root, Loader::Fabric, "1.21.4", &installed)
            .await
            .expect("dependency resolution should succeed");

        let ids: Vec<&str> = resolved.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids.len(), 3, "expected A, B, C exactly once; got {ids:?}");
        assert!(ids.contains(&"va"));
        assert!(ids.contains(&"vb"));
        assert!(ids.contains(&"vc"));

        handle.abort();
    }

    #[tokio::test]
    async fn search_and_version_endpoints_send_unswapped_query_params() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(4);

        let handle = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut req_buf = vec![0u8; 4096];
                let n = socket.read(&mut req_buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let target = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let body = if target.starts_with("/search") {
                    r#"{"hits":[],"offset":0,"limit":20,"total_hits":0}"#
                } else {
                    "[]"
                };
                let _ = tx.send(target).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let client =
            ModrinthClient::with_base_url_and_rate(format!("http://{addr}"), 100.0, 1000.0)
                .unwrap();

        client
            .search_projects_filtered(
                "sodium",
                Some(ProjectType::Mod),
                Some(Loader::Fabric),
                Some("1.21.4"),
                40,
                20,
            )
            .await
            .unwrap();
        let search_target = rx.recv().await.unwrap();
        let parsed_search = url::Url::parse(&format!("http://localhost{search_target}")).unwrap();
        let search_params: HashMap<String, String> =
            parsed_search.query_pairs().into_owned().collect();
        assert_eq!(search_params.get("offset").map(String::as_str), Some("40"));
        assert_eq!(search_params.get("limit").map(String::as_str), Some("20"));
        let facets = search_params.get("facets").expect("facets param present");
        assert!(facets.contains("project_type:mod"));
        assert!(facets.contains("categories:fabric"));
        assert!(facets.contains("versions:1.21.4"));

        client
            .get_project_versions_filtered(
                "AANobbMI",
                &["fabric".to_string()],
                &["1.21.4".to_string()],
            )
            .await
            .unwrap();
        let ver_target = rx.recv().await.unwrap();
        let parsed_ver = url::Url::parse(&format!("http://localhost{ver_target}")).unwrap();
        let ver_params: HashMap<String, String> = parsed_ver.query_pairs().into_owned().collect();
        assert_eq!(
            ver_params.get("loaders").map(String::as_str),
            Some(r#"["fabric"]"#)
        );
        assert_eq!(
            ver_params.get("game_versions").map(String::as_str),
            Some(r#"["1.21.4"]"#)
        );

        handle.abort();
    }

    #[test]
    fn user_agent_includes_package_version() {
        assert!(USER_AGENT.contains(env!("CARGO_PKG_VERSION")));
        assert!(USER_AGENT.starts_with("rustrinth/"));
    }

    #[tokio::test]
    async fn search_with_options_serializes_sort_index_and_category_facet() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(2);

        let handle = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut req_buf = vec![0u8; 4096];
            let n = socket.read(&mut req_buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&req_buf[..n]);
            let target = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            let _ = tx.send(target).await;
            let body = r#"{"hits":[],"offset":0,"limit":10,"total_hits":0}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        });

        let client =
            ModrinthClient::with_base_url_and_rate(format!("http://{addr}"), 100.0, 1000.0)
                .unwrap();

        client
            .search_projects_with_options(
                "sodium",
                Some(ProjectType::Mod),
                Some(Loader::Fabric),
                Some("1.21.4"),
                Some("  optimization  "),
                SearchSort::Downloads,
                0,
                10,
            )
            .await
            .unwrap();

        let target = rx.recv().await.unwrap();
        let parsed = url::Url::parse(&format!("http://localhost{target}")).unwrap();
        let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();

        assert_eq!(params.get("index").map(String::as_str), Some("downloads"));
        let facets: Vec<Vec<String>> =
            serde_json::from_str(params.get("facets").expect("facets param present")).unwrap();
        assert!(facets.contains(&vec!["categories:optimization".to_string()]));
        assert!(facets.contains(&vec!["project_type:mod".to_string()]));
        assert!(facets.contains(&vec!["categories:fabric".to_string()]));
        assert!(facets.contains(&vec!["versions:1.21.4".to_string()]));

        handle.abort();
    }
}
