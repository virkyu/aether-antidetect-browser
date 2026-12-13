use chrono::Utc;
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::browser::{
    cdp::{normalize_navigation_url, BrowserTabInfo},
    cookies::{
        clear_cookie_files, export_cookies_to_netscape, parse_cookies_input, profile_data_root,
        read_cookie_snapshot, read_pending_cookies, save_cookie_snapshot, save_pending_cookies,
        BrowserCookie, CookieExportResult, CookieImportResult, CookieSnapshotResponse,
    },
    guardian::GuardianProxyMeta,
    proxy_bridge::{UpstreamProxyConfig, UpstreamProxyType},
    LaunchProxyMode, ProcessManager,
};
use crate::database::{clear_activity_logs_db, load_activity_logs, record_activity_log, ActivityLogEntry};
use crate::models::{
    BrowserType, BulkCreateProfilesInput, CreateProfileInput, CreateProxyInput, FingerprintConfig,
    OsType, Profile, ProfileStatus, Proxy, ProxyCheckResult, ProxyProtocol, ProxyStatus,
    UpdateProfileInput,
};
use crate::services::proxy_service::test_proxy_connection;

pub struct ProfileService {
    pool: SqlitePool,
    process_mgr: ProcessManager,
}

impl ProfileService {
    pub fn new(pool: SqlitePool, process_mgr: ProcessManager) -> Self {
        Self { pool, process_mgr }
    }

    // ==========================================
    // PROFILES
    // ==========================================

    pub async fn cleanup_stale_running_profiles(&self) {
        let now = Utc::now().to_rfc3339();
        let _ = sqlx::query(
            "UPDATE profiles SET status = 'idle', pid = NULL, debugging_port = NULL, updated_at = ? WHERE status IN ('running', 'stopping')",
        )
        .bind(&now)
        .execute(&self.pool)
        .await;
    }

    pub async fn sync_exited_profiles(&self) -> Result<Vec<Profile>, String> {
        let reaped = self.process_mgr.reap_exited_sessions().await;
        if reaped.is_empty() {
            return Ok(Vec::new());
        }

        let now = Utc::now().to_rfc3339();
        let mut reaped_ids = Vec::with_capacity(reaped.len());
        for (id, runtime_sec) in reaped {
            let _ = sqlx::query(
                "UPDATE profiles SET status = 'idle', pid = NULL, debugging_port = NULL, total_runtime_sec = total_runtime_sec + ?, updated_at = ? WHERE id = ?",
            )
            .bind(runtime_sec as i64)
            .bind(&now)
            .bind(&id)
            .execute(&self.pool)
            .await;

            let name: Option<String> = sqlx::query("SELECT name FROM profiles WHERE id = ?")
                .bind(&id)
                .fetch_optional(&self.pool)
                .await
                .ok()
                .flatten()
                .map(|r| r.get("name"));

            self.log_event(
                "Profile Closed",
                "profile",
                Some(&id),
                name.as_deref().or(Some(&id)),
                Some(format!("Browser window closed · {}s", runtime_sec)),
                "success",
            )
            .await;

            reaped_ids.push(id);
        }

        let all = self.load_profiles_raw().await?;
        Ok(all
            .into_iter()
            .filter(|p| reaped_ids.contains(&p.id))
            .collect())
    }

    pub async fn get_profiles(&self) -> Result<Vec<Profile>, String> {
        let _ = self.sync_exited_profiles().await;
        self.load_profiles_raw().await
    }

    async fn load_profiles_raw(&self) -> Result<Vec<Profile>, String> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, group_id, group_name, tags, status, fingerprint,
                   proxy_id, proxy_summary, notes, is_favorite, is_pinned,
                   pid, debugging_port, last_launched_at, total_runtime_sec,
                   created_at, updated_at
            FROM profiles
            ORDER BY is_pinned DESC, last_launched_at DESC, created_at DESC
            "#
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let mut profiles = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.get("id");
            let name: String = row.get("name");
            let group_id: Option<String> = row.get("group_id");
            let group_name: Option<String> = row.get("group_name");
            let tags_str: String = row.get("tags");
            let tags: Vec<String> = serde_json::from_str(&tags_str).unwrap_or_default();
            let status_str: String = row.get("status");
            let mut status: ProfileStatus = serde_json::from_value(serde_json::Value::String(status_str))
                .unwrap_or(ProfileStatus::Idle);

            let fp_str: String = row.get("fingerprint");
            let fingerprint: FingerprintConfig = serde_json::from_str(&fp_str).unwrap_or_default();

            let proxy_id: Option<String> = row.get("proxy_id");
            let proxy_summary: Option<String> = row.get("proxy_summary");
            let notes: Option<String> = row.get("notes");
            let is_favorite: bool = row.get::<i64, _>("is_favorite") != 0;
            let is_pinned: bool = row.get::<i64, _>("is_pinned") != 0;
            let mut pid: Option<u32> = row.get::<Option<i64>, _>("pid").map(|p| p as u32);
            let mut debugging_port: Option<u16> = row.get::<Option<i64>, _>("debugging_port").map(|p| p as u16);
            let last_launched_at: Option<String> = row.get("last_launched_at");
            let total_runtime_sec: i64 = row.get("total_runtime_sec");
            let created_at: String = row.get("created_at");
            let updated_at: String = row.get("updated_at");

            // Check actual process supervisor state and self-heal stale DB rows
            if self.process_mgr.is_running(&id).await {
                status = ProfileStatus::Running;
                if let Some((active_pid, active_port, _)) = self.process_mgr.get_session_info(&id).await {
                    pid = Some(active_pid);
                    debugging_port = Some(active_port);
                }
            } else if status == ProfileStatus::Running || status == ProfileStatus::Stopping {
                status = ProfileStatus::Idle;
                pid = None;
                debugging_port = None;
                let _ = sqlx::query(
                    "UPDATE profiles SET status = 'idle', pid = NULL, debugging_port = NULL WHERE id = ?",
                )
                .bind(&id)
                .execute(&self.pool)
                .await;
            }

            profiles.push(Profile {
                id,
                name,
                group_id,
                group_name,
                tags,
                status,
                fingerprint,
                proxy_id,
                proxy_summary,
                notes,
                is_favorite,
                is_pinned,
                pid,
                debugging_port,
                last_launched_at,
                total_runtime_sec,
                created_at,
                updated_at,
            });
        }

        Ok(profiles)
    }

    pub async fn create_profile(&self, input: CreateProfileInput) -> Result<Profile, String> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let tags = input.tags.unwrap_or_default();
        let tags_json = serde_json::to_string(&tags).map_err(|e| e.to_string())?;
        let fp = input.fingerprint.unwrap_or_default();
        let fp_json = serde_json::to_string(&fp).map_err(|e| e.to_string())?;

        sqlx::query(
            r#"
            INSERT INTO profiles (
                id, name, group_id, group_name, tags, status, fingerprint,
                proxy_id, proxy_summary, notes, is_favorite, is_pinned,
                pid, debugging_port, last_launched_at, total_runtime_sec,
                created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, 'idle', ?, ?, ?, ?, 0, 0, NULL, NULL, NULL, 0, ?, ?)
            "#
        )
        .bind(&id)
        .bind(&input.name)
        .bind(&input.group_id)
        .bind(&input.group_name)
        .bind(&tags_json)
        .bind(&fp_json)
        .bind(&input.proxy_id)
        .bind(None::<String>)
        .bind(&input.notes)
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        self.log_event(
            "Profile Created",
            "profile",
            Some(&id),
            Some(&input.name),
            Some(format!(
                "{:?} / {:?} · {} · {}",
                fp.browser_type,
                fp.os_type,
                fp.timezone,
                if input.proxy_id.is_some() { "Proxied" } else { "Direct" }
            )),
            "success",
        )
        .await;

        Ok(Profile {
            id,
            name: input.name,
            group_id: input.group_id,
            group_name: input.group_name,
            tags,
            status: ProfileStatus::Idle,
            fingerprint: fp,
            proxy_id: input.proxy_id,
            proxy_summary: None,
            notes: input.notes,
            is_favorite: false,
            is_pinned: false,
            pid: None,
            debugging_port: None,
            last_launched_at: None,
            total_runtime_sec: 0,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub async fn bulk_create_profiles(&self, input: BulkCreateProfilesInput) -> Result<Vec<Profile>, String> {
        let mut created = Vec::with_capacity(input.count);
        let tags = input.tags.unwrap_or_else(|| vec!["bulk".to_string()]);

        for i in 1..=input.count {
            let name = format!("{} {:02}", input.name_prefix, i);
            let fp = if let Some(Some(custom_fp)) = input.fingerprints.as_ref().map(|fps| fps.get(i - 1)) {
                custom_fp.clone()
            } else {
                let mut default_fp = FingerprintConfig::default();
                default_fp.os_type = input.os_type.clone();
                default_fp.browser_type = input.browser_type.clone();
                default_fp.user_agent = match (&input.os_type, &input.browser_type) {
                    (OsType::Windows, BrowserType::Edge) => "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36 Edg/133.0.0.0".to_string(),
                    (OsType::Macos, BrowserType::Edge) => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36 Edg/133.0.0.0".to_string(),
                    (OsType::Macos, _) => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36".to_string(),
                    (OsType::Linux, BrowserType::Edge) => "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36 Edg/133.0.0.0".to_string(),
                    (OsType::Linux, _) => "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36".to_string(),
                    _ => default_fp.user_agent,
                };
                default_fp
            };

            // Distribute proxies if provided
            let proxy_id = if let Some(ref p_ids) = input.proxy_ids {
                if !p_ids.is_empty() {
                    Some(p_ids[(i - 1) % p_ids.len()].clone())
                } else {
                    None
                }
            } else {
                None
            };

            let profile = self.create_profile(CreateProfileInput {
                name,
                group_id: input.group_id.clone(),
                group_name: input.group_name.clone(),
                tags: Some(tags.clone()),
                fingerprint: Some(fp),
                proxy_id,
                notes: Some("Bulk generated profile".to_string()),
            }).await?;

            created.push(profile);
        }

        Ok(created)
    }

    pub async fn update_profile(&self, input: UpdateProfileInput) -> Result<Profile, String> {
        let now = Utc::now().to_rfc3339();

        if let Some(ref name) = input.name {
            sqlx::query("UPDATE profiles SET name = ?, updated_at = ? WHERE id = ?")
                .bind(name)
                .bind(&now)
                .bind(&input.id)
                .execute(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        }

        if let Some(ref group_id) = input.group_id {
            let gid = if group_id.trim().is_empty() {
                None
            } else {
                Some(group_id.clone())
            };
            sqlx::query("UPDATE profiles SET group_id = ?, updated_at = ? WHERE id = ?")
                .bind(&gid)
                .bind(&now)
                .bind(&input.id)
                .execute(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        }

        if let Some(ref group_name) = input.group_name {
            let gname = if group_name.trim().is_empty() {
                None
            } else {
                Some(group_name.clone())
            };
            sqlx::query("UPDATE profiles SET group_name = ?, updated_at = ? WHERE id = ?")
                .bind(&gname)
                .bind(&now)
                .bind(&input.id)
                .execute(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        }

        if let Some(ref tags) = input.tags {
            let tags_json = serde_json::to_string(tags).map_err(|e| e.to_string())?;
            sqlx::query("UPDATE profiles SET tags = ?, updated_at = ? WHERE id = ?")
                .bind(tags_json)
                .bind(&now)
                .bind(&input.id)
                .execute(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        }

        if let Some(ref fp) = input.fingerprint {
            let fp_json = serde_json::to_string(fp).map_err(|e| e.to_string())?;
            sqlx::query("UPDATE profiles SET fingerprint = ?, updated_at = ? WHERE id = ?")
                .bind(fp_json)
                .bind(&now)
                .bind(&input.id)
                .execute(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        }

        if let Some(ref notes) = input.notes {
            sqlx::query("UPDATE profiles SET notes = ?, updated_at = ? WHERE id = ?")
                .bind(notes)
                .bind(&now)
                .bind(&input.id)
                .execute(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        }

        sqlx::query("UPDATE profiles SET proxy_id = ?, updated_at = ? WHERE id = ?")
            .bind(&input.proxy_id)
            .bind(&now)
            .bind(&input.id)
            .execute(&self.pool)
            .await
            .map_err(|e| e.to_string())?;

        let profiles = self.get_profiles().await?;
        profiles
            .into_iter()
            .find(|p| p.id == input.id)
            .ok_or_else(|| "Profile not found after update".to_string())
    }

    pub async fn move_profiles_to_group(
        &self,
        ids: &[String],
        group_id: Option<String>,
        group_name: Option<String>,
    ) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        let gid = group_id.and_then(|g| if g.trim().is_empty() { None } else { Some(g) });
        let gname = group_name.and_then(|g| if g.trim().is_empty() { None } else { Some(g) });

        for id in ids {
            sqlx::query("UPDATE profiles SET group_id = ?, group_name = ?, updated_at = ? WHERE id = ?")
                .bind(&gid)
                .bind(&gname)
                .bind(&now)
                .bind(id)
                .execute(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub async fn delete_profile(&self, id: &str) -> Result<(), String> {
        // Stop if running
        if self.process_mgr.is_running(id).await {
            let _ = self.process_mgr.stop_profile(id).await;
        }

        sqlx::query("DELETE FROM profiles WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| e.to_string())?;

        self.log_event(
            "Profile Deleted",
            "profile",
            Some(id),
            Some(id),
            Some("Removed profile and detached runtime session".to_string()),
            "warn",
        )
        .await;

        Ok(())
    }

    pub async fn start_profile(&self, id: &str) -> Result<Profile, String> {
        let profiles = self.get_profiles().await?;
        let mut profile = profiles
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "Profile not found".to_string())?;

        // Retrieve proxy configuration if attached (HTTP/SOCKS5 routed via leak-proof local bridge)
        let mut selected_proxy: Option<Proxy> = None;
        if let Some(ref p_id) = profile.proxy_id {
            if let Ok(proxies) = self.get_proxies().await {
                selected_proxy = proxies.into_iter().find(|px| px.id == *p_id);
            }
        }

        let (pid, port) = if let Some(ref p) = selected_proxy {
            let auth_user = p.username.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let auth_pass = p.password.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let meta = GuardianProxyMeta {
                proxy_id: p.id.clone(),
                title: p.title.clone(),
                rotation_url: p.rotation_url.clone(),
            };

            match p.protocol {
                ProxyProtocol::Http | ProxyProtocol::Socks5 => {
                    let kind = match p.protocol {
                        ProxyProtocol::Socks5 => UpstreamProxyType::Socks5,
                        _ => UpstreamProxyType::Http,
                    };
                    let cfg = UpstreamProxyConfig {
                        kind,
                        host: p.host.clone(),
                        port: p.port as u16,
                        username: auth_user.map(str::to_string),
                        password: auth_pass.map(str::to_string),
                    };
                    self.process_mgr
                        .launch_profile(
                            id,
                            &profile.name,
                            &profile.fingerprint,
                            LaunchProxyMode::Bridge { cfg, meta },
                        )
                        .await?
                }
                ProxyProtocol::Https => {
                    let proxy_url = format!("https://{}:{}", p.host, p.port);
                    let auth = match (auth_user, auth_pass) {
                        (Some(u), Some(pw)) => Some((u, pw)),
                        _ => None,
                    };
                    self.process_mgr
                        .launch_profile(
                            id,
                            &profile.name,
                            &profile.fingerprint,
                            LaunchProxyMode::HttpsDirect {
                                proxy_url: &proxy_url,
                                auth,
                                meta,
                            },
                        )
                        .await?
                }
            }
        } else {
            self.process_mgr
                .launch_profile(id, &profile.name, &profile.fingerprint, LaunchProxyMode::None)
                .await?
        };

        let now = Utc::now().to_rfc3339();

        sqlx::query(
            "UPDATE profiles SET status = 'running', pid = ?, debugging_port = ?, last_launched_at = ?, updated_at = ? WHERE id = ?"
        )
        .bind(pid as i64)
        .bind(port as i64)
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        profile.status = ProfileStatus::Running;
        profile.pid = Some(pid);
        profile.debugging_port = Some(port);
        profile.last_launched_at = Some(now);

        let proxy_label = selected_proxy
            .as_ref()
            .map(|p| format!("{} ({}:{})", p.title, p.host, p.port))
            .unwrap_or_else(|| "Direct Network".to_string());
        self.log_event(
            "Profile Started",
            "profile",
            Some(id),
            Some(&profile.name),
            Some(format!("PID {} · CDP :{} · {}", pid, port, proxy_label)),
            "success",
        )
        .await;

        Ok(profile)
    }

    pub async fn stop_profile(&self, id: &str) -> Result<Profile, String> {
        let runtime_sec = self.process_mgr.stop_profile(id).await.unwrap_or(0);
        let now = Utc::now().to_rfc3339();

        sqlx::query(
            "UPDATE profiles SET status = 'idle', pid = NULL, debugging_port = NULL, total_runtime_sec = total_runtime_sec + ?, updated_at = ? WHERE id = ?"
        )
        .bind(runtime_sec as i64)
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let profiles = self.get_profiles().await?;
        let prof = profiles
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "Profile not found after stop".to_string())?;

        self.log_event(
            "Profile Stopped",
            "profile",
            Some(id),
            Some(&prof.name),
            Some(format!("Session duration: {}s", runtime_sec)),
            "success",
        )
        .await;

        Ok(prof)
    }

    pub async fn toggle_favorite(&self, id: &str) -> Result<Profile, String> {
        sqlx::query("UPDATE profiles SET is_favorite = NOT is_favorite WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| e.to_string())?;

        let profiles = self.get_profiles().await?;
        profiles
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "Profile not found".to_string())
    }

    pub async fn toggle_pin(&self, id: &str) -> Result<Profile, String> {
        sqlx::query("UPDATE profiles SET is_pinned = NOT is_pinned WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| e.to_string())?;

        let profiles = self.get_profiles().await?;
        profiles
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "Profile not found".to_string())
    }

    // ==========================================
    // PROXIES
    // ==========================================

    pub async fn get_proxies(&self) -> Result<Vec<Proxy>, String> {
        let rows = sqlx::query(
            r#"
            SELECT id, title, protocol, host, port, username, password, rotation_url,
                   status, latency_ms, exit_ip, country_code, country_name,
                   last_checked_at, error_message, tags, created_at, updated_at
            FROM proxies
            ORDER BY created_at DESC
            "#
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let mut proxies = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.get("id");
            let title: String = row.get("title");
            let proto_str: String = row.get("protocol");
            let protocol = match proto_str.to_lowercase().as_str() {
                "https" => ProxyProtocol::Https,
                "socks5" => ProxyProtocol::Socks5,
                _ => ProxyProtocol::Http,
            };
            let host: String = row.get("host");
            let port: u16 = row.get::<i64, _>("port") as u16;
            let username: Option<String> = row.get("username");
            let password: Option<String> = row.get("password");
            let rotation_url: Option<String> = row.get("rotation_url");
            let status_str: String = row.get("status");
            let status = match status_str.as_str() {
                "active" => ProxyStatus::Active,
                "failed" => ProxyStatus::Failed,
                "testing" => ProxyStatus::Testing,
                _ => ProxyStatus::Untested,
            };
            let latency_ms: Option<u64> = row.get::<Option<i64>, _>("latency_ms").map(|l| l as u64);
            let exit_ip: Option<String> = row.get("exit_ip");
            let country_code: Option<String> = row.get("country_code");
            let country_name: Option<String> = row.get("country_name");
            let last_checked_at: Option<String> = row.get("last_checked_at");
            let error_message: Option<String> = row.get("error_message");
            let tags_str: String = row.get("tags");
            let tags: Vec<String> = serde_json::from_str(&tags_str).unwrap_or_default();
            let created_at: String = row.get("created_at");
            let updated_at: String = row.get("updated_at");

            proxies.push(Proxy {
                id,
                title,
                protocol,
                host,
                port,
                username,
                password,
                rotation_url,
                status,
                latency_ms,
                exit_ip,
                country_code,
                country_name,
                last_checked_at,
                error_message,
                tags,
                created_at,
                updated_at,
            });
        }

        Ok(proxies)
    }

    pub async fn create_proxy(&self, input: CreateProxyInput) -> Result<Proxy, String> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let title = input.title.unwrap_or_else(|| format!("{}:{}", input.host, input.port));
        let tags = input.tags.unwrap_or_default();
        let tags_json = serde_json::to_string(&tags).map_err(|e| e.to_string())?;

        let proto_str = match input.protocol {
            ProxyProtocol::Http => "http",
            ProxyProtocol::Https => "https",
            ProxyProtocol::Socks5 => "socks5",
        };

        sqlx::query(
            r#"
            INSERT INTO proxies (
                id, title, protocol, host, port, username, password, rotation_url,
                status, latency_ms, exit_ip, country_code, country_name,
                last_checked_at, error_message, tags, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'untested', NULL, NULL, NULL, NULL, NULL, NULL, ?, ?, ?)
            "#
        )
        .bind(&id)
        .bind(&title)
        .bind(proto_str)
        .bind(&input.host)
        .bind(input.port as i64)
        .bind(&input.username)
        .bind(&input.password)
        .bind(&input.rotation_url)
        .bind(&tags_json)
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        self.log_event(
            "Proxy Added",
            "proxy",
            Some(&id),
            Some(&title),
            Some(format!("{}:{} ({})", input.host, input.port, proto_str.to_uppercase())),
            "success",
        )
        .await;

        Ok(Proxy {
            id,
            title,
            protocol: input.protocol,
            host: input.host,
            port: input.port,
            username: input.username,
            password: input.password,
            rotation_url: input.rotation_url,
            status: ProxyStatus::Untested,
            latency_ms: None,
            exit_ip: None,
            country_code: None,
            country_name: None,
            last_checked_at: None,
            error_message: None,
            tags,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub async fn bulk_import_proxies(&self, text: &str) -> Result<Vec<Proxy>, String> {
        let mut created = Vec::new();
        for line in text.lines() {
            let clean = line.trim();
            if clean.is_empty() {
                continue;
            }

            // Supported formats:
            // 1. host:port:login:password
            // 2. host:port
            // 3. login:password@host:port
            // 4. socks5://login:password@host:port or http://host:port:login:password
            let mut protocol = ProxyProtocol::Http;
            let mut rest = clean;

            if rest.starts_with("socks5://") {
                protocol = ProxyProtocol::Socks5;
                rest = &rest[9..];
            } else if rest.starts_with("https://") {
                protocol = ProxyProtocol::Https;
                rest = &rest[8..];
            } else if rest.starts_with("http://") {
                protocol = ProxyProtocol::Http;
                rest = &rest[7..];
            }

            let (host, port, username, password) = if rest.contains('@') {
                let parts: Vec<&str> = rest.splitn(2, '@').collect();
                let auth_parts: Vec<&str> = parts[0].splitn(2, ':').collect();
                let host_parts: Vec<&str> = parts[1].split(':').collect();

                let u = auth_parts.get(0).map(|s| s.to_string());
                let p = auth_parts.get(1).map(|s| s.to_string());
                let h = host_parts.get(0).unwrap_or(&"").to_string();
                let port: u16 = host_parts.get(1).and_then(|p| p.parse().ok()).unwrap_or(8080);
                (h, port, u, p)
            } else {
                let parts: Vec<&str> = rest.split(':').collect();
                if parts.len() >= 4 {
                    // host:port:login:password
                    let h = parts[0].to_string();
                    let port: u16 = parts[1].parse().unwrap_or(8080);
                    let u = Some(parts[2].to_string());
                    let p = Some(parts[3..].join(":"));
                    (h, port, u, p)
                } else if parts.len() >= 2 {
                    // host:port
                    let h = parts[0].to_string();
                    let port: u16 = parts[1].parse().unwrap_or(8080);
                    (h, port, None, None)
                } else {
                    continue;
                }
            };

            if !host.is_empty() {
                let p = self.create_proxy(CreateProxyInput {
                    title: None,
                    protocol,
                    host,
                    port,
                    username,
                    password,
                    rotation_url: None,
                    tags: Some(vec!["imported".to_string()]),
                }).await?;

                created.push(p);
            }
        }

        Ok(created)
    }

    pub async fn delete_proxy(&self, id: &str) -> Result<(), String> {
        sqlx::query("DELETE FROM proxies WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| e.to_string())?;

        // Nullify proxy reference in profiles
        let _ = sqlx::query("UPDATE profiles SET proxy_id = NULL WHERE proxy_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await;

        self.log_event(
            "Proxy Deleted",
            "proxy",
            Some(id),
            Some(id),
            Some("Proxy removed from pool".to_string()),
            "warn",
        )
        .await;

        Ok(())
    }

    pub async fn check_proxy(&self, id: &str) -> Result<ProxyCheckResult, String> {
        let proxies = self.get_proxies().await?;
        let proxy = proxies
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "Proxy not found".to_string())?;

        let result = test_proxy_connection(&proxy).await;
        let now = Utc::now().to_rfc3339();
        let status_str = match result.status {
            ProxyStatus::Active => "active",
            ProxyStatus::Failed => "failed",
            _ => "untested",
        };

        sqlx::query(
            "UPDATE proxies SET status = ?, latency_ms = ?, exit_ip = ?, country_code = ?, country_name = ?, error_message = ?, last_checked_at = ?, updated_at = ? WHERE id = ?"
        )
        .bind(status_str)
        .bind(result.latency_ms.map(|l| l as i64))
        .bind(&result.exit_ip)
        .bind(&result.country_code)
        .bind(&result.country_name)
        .bind(&result.error_message)
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let (log_status, log_details) = match result.status {
            ProxyStatus::Active => (
                "success",
                format!(
                    "Exit IP: {} ({}) · {}ms",
                    result.exit_ip.as_deref().unwrap_or("?"),
                    result.country_code.as_deref().unwrap_or("--"),
                    result.latency_ms.unwrap_or(0)
                ),
            ),
            _ => (
                "error",
                result
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "Connection failed".to_string()),
            ),
        };
        self.log_event(
            "Proxy Checked",
            "proxy",
            Some(id),
            Some(&proxy.title),
            Some(log_details),
            log_status,
        )
        .await;

        Ok(result)
    }

    pub async fn get_profile_cookies(&self, id: &str) -> Result<CookieSnapshotResponse, String> {
        let profile_dir = profile_data_root(id);
        if let Some(cdp) = self.process_mgr.get_active_cdp_sender(id).await {
            if let Ok(live) = cdp.get_cookies().await {
                let _ = save_cookie_snapshot(&profile_dir, &live).await;
                return Ok(CookieSnapshotResponse {
                    cookies: live,
                    is_running: true,
                    from_cache: false,
                    has_pending: false,
                    pending_count: 0,
                });
            }
        }

        let snapshot = read_cookie_snapshot(&profile_dir).await.unwrap_or_default();
        let pending = read_pending_cookies(&profile_dir).await;
        let pending_count = pending.len();
        let cookies = merge_cookie_lists(snapshot, pending);

        Ok(CookieSnapshotResponse {
            cookies,
            is_running: self.process_mgr.is_running(id).await,
            from_cache: true,
            has_pending: pending_count > 0,
            pending_count,
        })
    }

    pub async fn import_profile_cookies(
        &self,
        id: &str,
        raw: &str,
    ) -> Result<CookieImportResult, String> {
        let (detected_format, parsed, mut skipped) = parse_cookies_input(raw)?;
        let profile_dir = profile_data_root(id);

        if let Some(cdp) = self.process_mgr.get_active_cdp_sender(id).await {
            let (imported, cdp_skipped) = cdp.set_cookies(&parsed).await?;
            skipped += cdp_skipped;
            let live = cdp.get_cookies().await.unwrap_or(parsed);
            let _ = save_cookie_snapshot(&profile_dir, &live).await;
            self.log_event(
                "Cookies Imported",
                "cookies",
                Some(id),
                Some(id),
                Some(format!("Injected {} live cookies ({})", imported, detected_format.to_uppercase())),
                "success",
            )
            .await;
            return Ok(CookieImportResult {
                imported,
                skipped,
                detected_format,
                queued: false,
                cookies: live,
            });
        }

        let existing_pending = read_pending_cookies(&profile_dir).await;
        let merged_pending = merge_cookie_lists(existing_pending, parsed.clone());
        save_pending_cookies(&profile_dir, &merged_pending).await?;

        let snapshot = read_cookie_snapshot(&profile_dir).await.unwrap_or_default();
        let combined = merge_cookie_lists(snapshot, merged_pending);

        self.log_event(
            "Cookies Queued",
            "cookies",
            Some(id),
            Some(id),
            Some(format!("Queued {} cookies ({}) for next launch", parsed.len(), detected_format.to_uppercase())),
            "success",
        )
        .await;

        Ok(CookieImportResult {
            imported: parsed.len(),
            skipped,
            detected_format,
            queued: true,
            cookies: combined,
        })
    }

    pub async fn clear_profile_cookies(&self, id: &str) -> Result<(), String> {
        let profile_dir = profile_data_root(id);
        clear_cookie_files(&profile_dir).await;
        if let Some(cdp) = self.process_mgr.get_active_cdp_sender(id).await {
            cdp.clear_cookies().await?;
        }
        self.log_event(
            "Cookies Cleared",
            "cookies",
            Some(id),
            Some(id),
            Some("Cleared browser cookies and session queue".to_string()),
            "warn",
        )
        .await;
        Ok(())
    }

    pub async fn export_profile_cookies(&self, id: &str) -> Result<CookieExportResult, String> {
        let snap = self.get_profile_cookies(id).await?;
        let json = serde_json::to_string_pretty(&snap.cookies).map_err(|e| e.to_string())?;
        let netscape = export_cookies_to_netscape(&snap.cookies);
        Ok(CookieExportResult {
            json,
            netscape,
            count: snap.cookies.len(),
            from_cache: snap.from_cache,
        })
    }

    pub async fn get_activity_logs(&self, limit: i64) -> Result<Vec<ActivityLogEntry>, String> {
        load_activity_logs(&self.pool, limit).await
    }

    pub async fn clear_activity_logs(&self) -> Result<(), String> {
        clear_activity_logs_db(&self.pool).await
    }

    pub async fn get_profile_tabs(&self, id: &str) -> Result<Vec<BrowserTabInfo>, String> {
        let Some(cdp) = self.process_mgr.get_active_cdp_sender(id).await else {
            return Ok(Vec::new());
        };
        cdp.list_tabs().await
    }

    pub async fn open_profile_url(&self, id: &str, raw_url: &str) -> Result<String, String> {
        let cdp = self
            .process_mgr
            .get_active_cdp_sender(id)
            .await
            .ok_or_else(|| "Profile is not running".to_string())?;
        let normalized = normalize_navigation_url(raw_url)?;
        let tid = cdp.open_tab_async(&normalized).await?;
        self.log_event(
            "Tab Opened",
            "profile",
            Some(id),
            Some(id),
            Some(normalized),
            "success",
        )
        .await;
        Ok(tid)
    }

    pub async fn activate_profile_tab(&self, id: &str, target_id: &str) -> Result<(), String> {
        let cdp = self
            .process_mgr
            .get_active_cdp_sender(id)
            .await
            .ok_or_else(|| "Profile is not running".to_string())?;
        cdp.activate_tab(target_id).await
    }

    pub async fn close_profile_tab(&self, id: &str, target_id: &str) -> Result<(), String> {
        let cdp = self
            .process_mgr
            .get_active_cdp_sender(id)
            .await
            .ok_or_else(|| "Profile is not running".to_string())?;
        cdp.close_tab(target_id).await
    }

    pub async fn bulk_open_url(&self, ids: &[String], raw_url: &str) -> Result<usize, String> {
        let normalized = normalize_navigation_url(raw_url)?;
        let mut opened = 0usize;
        for id in ids {
            if let Some(cdp) = self.process_mgr.get_active_cdp_sender(id).await {
                if cdp.open_tab_async(&normalized).await.is_ok() {
                    opened += 1;
                }
            }
        }
        if opened > 0 {
            self.log_event(
                "Bulk URL Launched",
                "profile",
                None,
                Some(&format!("{} windows", opened)),
                Some(normalized),
                "success",
            )
            .await;
        }
        Ok(opened)
    }

    async fn log_event(
        &self,
        action: &str,
        entity_type: &str,
        entity_id: Option<&str>,
        entity_name: Option<&str>,
        details: Option<String>,
        status: &str,
    ) {
        let _ = record_activity_log(
            &self.pool,
            action,
            entity_type,
            entity_id,
            entity_name,
            details.as_deref(),
            status,
        )
        .await;
    }
}

fn merge_cookie_lists(
    mut base: Vec<BrowserCookie>,
    incoming: Vec<BrowserCookie>,
) -> Vec<BrowserCookie> {
    for c in incoming {
        base.retain(|e| !(e.domain == c.domain && e.name == c.name && e.path == c.path));
        base.push(c);
    }
    base
}
