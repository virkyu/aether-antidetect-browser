use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Json},
    routing::{get, post},
    Router,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{oneshot, Mutex, RwLock};
use tower_http::cors::CorsLayer;
use uuid::Uuid;

use crate::browser::cdp::CdpCommandSender;
use crate::browser::proxy_bridge::{ProxyEpoch, UpstreamProxyConfig, UpstreamProxyType};
use crate::models::{FingerprintConfig, GeolocationConfig, Proxy, ProxyProtocol, ProxyStatus};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardianSettings {
    pub expected_country: String,
    pub ip_change_guard_enabled: bool,
    pub check_interval_sec: u64,
}

impl Default for GuardianSettings {
    fn default() -> Self {
        Self {
            expected_country: "PL".to_string(),
            ip_change_guard_enabled: true,
            check_interval_sec: 12,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FraudFactor {
    pub label: String,
    pub points: i32,
    pub severity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScamalyticsReport {
    pub score: Option<i32>,
    pub risk: String,
    pub url: String,
    pub summary: String,
    pub is_blacklisted_external: Option<bool>,
    pub datacenter: Option<bool>,
    pub anonymizing_vpn: Option<bool>,
    pub tor_exit_node: Option<bool>,
    pub server: Option<bool>,
    pub public_proxy: Option<bool>,
    pub web_proxy: Option<bool>,
    pub residential_proxy: Option<bool>,
    pub blacklists: Vec<String>,
    pub fetched_ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpCheckReport {
    pub ip: String,
    pub country_code: String,
    pub country_name: String,
    pub region: String,
    pub city: String,
    pub timezone: String,
    pub isp: String,
    pub org: String,
    pub asn: String,
    pub reverse_dns: String,
    pub is_proxy: bool,
    pub is_hosting: bool,
    pub is_mobile: bool,
    pub fraud_score: i32,
    pub risk_level: String,
    #[serde(default)]
    pub scamalytics_score: Option<i32>,
    #[serde(default)]
    pub scamalytics: Option<ScamalyticsReport>,
    pub expected_country: String,
    pub country_matches_expected: bool,
    pub profile_timezone: String,
    pub timezone_matches_profile: bool,
    pub proxy_used: bool,
    pub proxy_id: Option<String>,
    pub proxy_title: String,
    pub has_rotation_url: bool,
    pub checked_at: String,
    pub factors: Vec<FraudFactor>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpChangeAlert {
    pub alert_id: String,
    pub old_report: IpCheckReport,
    pub new_report: IpCheckReport,
    pub confirmed: bool,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpStateResponse {
    pub pending_change: Option<IpChangeAlert>,
    pub expected_country: String,
    pub latest_ip: Option<IpCheckReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpHistoryEntry {
    pub id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub ip: String,
    pub country_code: String,
    pub country_name: String,
    pub city: String,
    pub isp: String,
    pub fraud_score: i32,
    pub risk_level: String,
    #[serde(default)]
    pub scamalytics_score: Option<i32>,
    pub is_proxy: bool,
    pub is_hosting: bool,
    pub is_mobile: bool,
    pub proxy_used: bool,
    pub proxy_id: Option<String>,
    pub proxy_title: String,
    pub source: String,
    pub checked_at: String,
    pub seen_count: i64,
}

#[derive(Debug, Clone)]
pub struct GuardianProxyMeta {
    pub proxy_id: String,
    pub title: String,
    pub rotation_url: Option<String>,
}

pub struct GuardianSession {
    pub profile_id: String,
    pub profile_name: String,
    pub fp: FingerprintConfig,
    pub shared_cfg: Option<Arc<RwLock<Option<UpstreamProxyConfig>>>>,
    pub epoch: Option<Arc<ProxyEpoch>>,
    pub cdp_sender: CdpCommandSender,
    pub proxy_meta: Option<GuardianProxyMeta>,
    pub baseline_ip: Option<IpCheckReport>,
    pub latest_ip: Option<IpCheckReport>,
    pub pending_change: Option<IpChangeAlert>,
    pub is_refreshing: bool,
    pub monitor_stop_tx: Option<oneshot::Sender<()>>,
}

pub struct GuardianService {
    pub port: u16,
    pub pool: SqlitePool,
    pub settings: Arc<RwLock<GuardianSettings>>,
    pub sessions: Arc<Mutex<HashMap<String, GuardianSession>>>,
}

impl GuardianService {
    pub async fn start(pool: SqlitePool) -> Result<Arc<Self>, String> {
        let _ = ensure_ip_history_table(&pool).await;
        let initial_settings = load_guardian_settings_from_db(&pool).await;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed to bind Guardian HTTP server: {}", e))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed to inspect Guardian local port: {}", e))?
            .port();

        let service = Arc::new(Self {
            port,
            pool,
            settings: Arc::new(RwLock::new(initial_settings)),
            sessions: Arc::new(Mutex::new(HashMap::new())),
        });

        let router = Router::new()
            .route("/start", get(handle_start_page))
            .route("/ip-changed", get(handle_ip_changed_page))
            .route("/api/check", get(handle_api_check).post(handle_api_check))
            .route("/api/refresh-proxy", post(handle_api_refresh_proxy))
            .route("/api/proxies", get(handle_api_proxies))
            .route("/api/ip-state", get(handle_api_ip_state))
            .route("/api/ip-history", get(handle_api_ip_history))
            .route("/api/ip-history/clear", post(handle_api_ip_history_clear))
            .route("/api/confirm-ip-change", post(handle_api_confirm_ip_change))
            .route("/api/simulate-ip-change", post(handle_api_simulate_ip_change))
            .layer(CorsLayer::permissive())
            .with_state(Arc::clone(&service));

        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, router).await {
                tracing::error!("Guardian HTTP server stopped: {}", e);
            }
        });

        tracing::info!("Aether IP & Fraud Guardian server listening on http://127.0.0.1:{}", port);
        Ok(service)
    }

    pub async fn register_session(
        self: &Arc<Self>,
        profile_id: String,
        profile_name: String,
        fp: FingerprintConfig,
        shared_cfg: Option<Arc<RwLock<Option<UpstreamProxyConfig>>>>,
        epoch: Option<Arc<ProxyEpoch>>,
        cdp_sender: CdpCommandSender,
        proxy_meta: Option<GuardianProxyMeta>,
    ) {
        self.unregister_session(&profile_id).await;

        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

        {
            let mut map = self.sessions.lock().await;
            map.insert(
                profile_id.clone(),
                GuardianSession {
                    profile_id: profile_id.clone(),
                    profile_name,
                    fp,
                    shared_cfg,
                    epoch,
                    cdp_sender,
                    proxy_meta,
                    baseline_ip: None,
                    latest_ip: None,
                    pending_change: None,
                    is_refreshing: false,
                    monitor_stop_tx: Some(stop_tx),
                },
            );
        }

        // Spawn periodic background IP-change monitor loop for this profile
        let svc = Arc::clone(self);
        let pid = profile_id;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(6)).await;
            loop {
                let interval_secs = {
                    let s = svc.settings.read().await;
                    s.check_interval_sec.max(8)
                };
                tokio::select! {
                    _ = &mut stop_rx => {
                        tracing::debug!("IP monitor stopped for profile {}", pid);
                        break;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(interval_secs)) => {
                        svc.poll_profile_ip_change(&pid).await;
                    }
                }
            }
        });
    }

    pub async fn set_cdp_sender(&self, profile_id: &str, cdp_sender: CdpCommandSender) {
        let mut map = self.sessions.lock().await;
        if let Some(sess) = map.get_mut(profile_id) {
            sess.cdp_sender = cdp_sender;
        }
    }

    pub async fn unregister_session(&self, profile_id: &str) {
        let mut map = self.sessions.lock().await;
        if let Some(mut sess) = map.remove(profile_id) {
            if let Some(tx) = sess.monitor_stop_tx.take() {
                let _ = tx.send(());
            }
        }
    }

    pub async fn get_settings(&self) -> GuardianSettings {
        self.settings.read().await.clone()
    }

    pub async fn update_settings(&self, next: GuardianSettings) -> Result<GuardianSettings, String> {
        let clean = GuardianSettings {
            expected_country: if next.expected_country.trim().is_empty() {
                "PL".to_string()
            } else {
                next.expected_country.trim().to_uppercase()
            },
            ip_change_guard_enabled: next.ip_change_guard_enabled,
            check_interval_sec: next.check_interval_sec.max(6),
        };
        save_guardian_settings_to_db(&self.pool, &clean).await?;
        *self.settings.write().await = clean.clone();
        Ok(clean)
    }

    async fn poll_profile_ip_change(self: &Arc<Self>, profile_id: &str) {
        let guard_enabled = self.settings.read().await.ip_change_guard_enabled;
        if !guard_enabled {
            return;
        }

        let (upstream_opt, baseline_opt, should_skip) = {
            let map = self.sessions.lock().await;
            let Some(sess) = map.get(profile_id) else {
                return;
            };
            let skip = sess.is_refreshing
                || sess.proxy_meta.is_none()
                || sess.pending_change.as_ref().is_some_and(|p| !p.confirmed);
            let upstream = match &sess.shared_cfg {
                Some(arc_cfg) => arc_cfg.read().await.clone(),
                None => None,
            };
            (upstream, sess.baseline_ip.clone(), skip)
        };

        if should_skip || upstream_opt.is_none() {
            return;
        }

        let Some(baseline) = baseline_opt else {
            return;
        };

        let Ok(current_ip) = fetch_quick_exit_ip(upstream_opt.as_ref()).await else {
            return;
        };

        if current_ip == baseline.ip || current_ip.is_empty() {
            return;
        }

        // IP has changed! Fetch full Fraud Analytics report BEFORE prompting
        let settings = self.settings.read().await.clone();
        let (profile_name, fp, proxy_meta, cdp_sender) = {
            let map = self.sessions.lock().await;
            let Some(sess) = map.get(profile_id) else {
                return;
            };
            (
                sess.profile_name.clone(),
                sess.fp.clone(),
                sess.proxy_meta.clone(),
                sess.cdp_sender.clone(),
            )
        };

        let new_report = inspect_ip_and_fraud(
            upstream_opt.as_ref(),
            proxy_meta.as_ref(),
            &fp,
            &settings,
        )
        .await;

        let alert = IpChangeAlert {
            alert_id: Uuid::new_v4().to_string(),
            old_report: baseline,
            new_report: new_report.clone(),
            confirmed: false,
            timestamp: Utc::now().to_rfc3339(),
        };

        {
            let mut map = self.sessions.lock().await;
            if let Some(sess) = map.get_mut(profile_id) {
                sess.latest_ip = Some(new_report.clone());
                sess.pending_change = Some(alert);
            }
        }

        if new_report.error.is_none() {
            let _ = record_ip_history_entry(
                &self.pool,
                profile_id,
                &profile_name,
                &new_report,
                "auto-change",
            )
            .await;
        }

        // Immediately open the new /ip-changed Fraud Analytics tab via CDP
        let tab_url = format!(
            "http://127.0.0.1:{}/ip-changed?profileId={}",
            self.port, profile_id
        );
        cdp_sender.open_tab(&tab_url);
    }
}

async fn load_guardian_settings_from_db(pool: &SqlitePool) -> GuardianSettings {
    let mut cfg = GuardianSettings::default();
    if let Ok(rows) = sqlx::query("SELECT key, value FROM app_settings")
        .fetch_all(pool)
        .await
    {
        for row in rows {
            let key: String = row.get("key");
            let val: String = row.get("value");
            match key.as_str() {
                "expected_country" if !val.trim().is_empty() => {
                    cfg.expected_country = val.trim().to_uppercase();
                }
                "ip_change_guard_enabled" => {
                    cfg.ip_change_guard_enabled = val != "false";
                }
                _ => {}
            }
        }
    }
    cfg
}

async fn save_guardian_settings_to_db(
    pool: &SqlitePool,
    cfg: &GuardianSettings,
) -> Result<(), String> {
    sqlx::query(
        "INSERT OR REPLACE INTO app_settings (key, value) VALUES ('expected_country', ?), ('ip_change_guard_enabled', ?)",
    )
    .bind(&cfg.expected_country)
    .bind(if cfg.ip_change_guard_enabled { "true" } else { "false" })
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn ensure_ip_history_table(pool: &SqlitePool) -> Result<(), String> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS guardian_ip_history (
            id TEXT PRIMARY KEY,
            profile_id TEXT NOT NULL,
            profile_name TEXT NOT NULL,
            ip TEXT NOT NULL,
            country_code TEXT NOT NULL,
            country_name TEXT NOT NULL,
            city TEXT NOT NULL,
            isp TEXT NOT NULL,
            fraud_score INTEGER NOT NULL,
            risk_level TEXT NOT NULL,
            scamalytics_score INTEGER,
            is_proxy INTEGER NOT NULL DEFAULT 0,
            is_hosting INTEGER NOT NULL DEFAULT 0,
            is_mobile INTEGER NOT NULL DEFAULT 0,
            proxy_used INTEGER NOT NULL DEFAULT 0,
            proxy_id TEXT,
            proxy_title TEXT NOT NULL,
            source TEXT NOT NULL,
            checked_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_guardian_ip_history_checked_at
            ON guardian_ip_history (checked_at DESC);
        CREATE INDEX IF NOT EXISTS idx_guardian_ip_history_profile
            ON guardian_ip_history (profile_id, checked_at DESC);
        "#,
    )
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;

    // Upgrade existing SQLite databases created prior to Scamalytics tracking
    let _ = sqlx::query("ALTER TABLE guardian_ip_history ADD COLUMN scamalytics_score INTEGER")
        .execute(pool)
        .await;

    Ok(())
}

pub async fn record_ip_history_entry(
    pool: &SqlitePool,
    profile_id: &str,
    profile_name: &str,
    report: &IpCheckReport,
    source: &str,
) -> Result<(), String> {
    let ip_trimmed = report.ip.trim();
    if report.error.is_some()
        || ip_trimmed.is_empty()
        || ip_trimmed == "Offline / Timeout"
        || ip_trimmed == "Unknown"
    {
        return Ok(());
    }

    ensure_ip_history_table(pool).await?;

    let checked_at = if report.checked_at.trim().is_empty() {
        Utc::now().to_rfc3339()
    } else {
        report.checked_at.clone()
    };
    let clean_profile_name = if profile_name.trim().is_empty() {
        profile_id
    } else {
        profile_name
    };

    // Deduplicate consecutive identical IP + proxy checks for the same profile
    if let Ok(Some(last_row)) = sqlx::query(
        "SELECT id, ip, proxy_title FROM guardian_ip_history WHERE profile_id = ? ORDER BY checked_at DESC, rowid DESC LIMIT 1",
    )
    .bind(profile_id)
    .fetch_optional(pool)
    .await
    {
        let last_id: String = last_row.get("id");
        let last_ip: String = last_row.get("ip");
        let last_proxy_title: String = last_row.get("proxy_title");
        if last_ip == ip_trimmed && last_proxy_title == report.proxy_title {
            sqlx::query(
                r#"
                UPDATE guardian_ip_history
                SET profile_name = ?,
                    country_code = ?,
                    country_name = ?,
                    city = ?,
                    isp = ?,
                    fraud_score = ?,
                    risk_level = ?,
                    scamalytics_score = ?,
                    is_proxy = ?,
                    is_hosting = ?,
                    is_mobile = ?,
                    proxy_used = ?,
                    proxy_id = ?,
                    source = ?,
                    checked_at = ?
                WHERE id = ?
                "#,
            )
            .bind(clean_profile_name)
            .bind(&report.country_code)
            .bind(&report.country_name)
            .bind(&report.city)
            .bind(if !report.isp.is_empty() { &report.isp } else { &report.org })
            .bind(report.fraud_score)
            .bind(&report.risk_level)
            .bind(report.scamalytics_score)
            .bind(if report.is_proxy { 1 } else { 0 })
            .bind(if report.is_hosting { 1 } else { 0 })
            .bind(if report.is_mobile { 1 } else { 0 })
            .bind(if report.proxy_used { 1 } else { 0 })
            .bind(&report.proxy_id)
            .bind(source)
            .bind(&checked_at)
            .bind(&last_id)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
            return Ok(());
        }
    }

    sqlx::query(
        r#"
        INSERT INTO guardian_ip_history (
            id, profile_id, profile_name, ip, country_code, country_name, city, isp,
            fraud_score, risk_level, scamalytics_score, is_proxy, is_hosting, is_mobile,
            proxy_used, proxy_id, proxy_title, source, checked_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(Uuid::new_v4().to_string())
    .bind(profile_id)
    .bind(clean_profile_name)
    .bind(ip_trimmed)
    .bind(&report.country_code)
    .bind(&report.country_name)
    .bind(&report.city)
    .bind(if !report.isp.is_empty() { &report.isp } else { &report.org })
    .bind(report.fraud_score)
    .bind(&report.risk_level)
    .bind(report.scamalytics_score)
    .bind(if report.is_proxy { 1 } else { 0 })
    .bind(if report.is_hosting { 1 } else { 0 })
    .bind(if report.is_mobile { 1 } else { 0 })
    .bind(if report.proxy_used { 1 } else { 0 })
    .bind(&report.proxy_id)
    .bind(&report.proxy_title)
    .bind(source)
    .bind(&checked_at)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;

    // Cap stored rows at 500 most recent entries
    let _ = sqlx::query(
        "DELETE FROM guardian_ip_history WHERE id NOT IN (SELECT id FROM guardian_ip_history ORDER BY checked_at DESC, rowid DESC LIMIT 500)",
    )
    .execute(pool)
    .await;

    Ok(())
}

pub async fn load_ip_history_from_db(
    pool: &SqlitePool,
    profile_id: Option<&str>,
    limit: i64,
) -> Result<Vec<IpHistoryEntry>, String> {
    ensure_ip_history_table(pool).await?;
    let capped_limit = limit.clamp(1, 200);

    let rows = sqlx::query(
        r#"
        SELECT
            g1.id, g1.profile_id, g1.profile_name, g1.ip, g1.country_code, g1.country_name,
            g1.city, g1.isp, g1.fraud_score, g1.risk_level, g1.scamalytics_score,
            g1.is_proxy, g1.is_hosting, g1.is_mobile, g1.proxy_used, g1.proxy_id,
            g1.proxy_title, g1.source, g1.checked_at,
            (SELECT COUNT(*) FROM guardian_ip_history g2 WHERE g2.ip = g1.ip) AS seen_count
        FROM guardian_ip_history g1
        WHERE (? IS NULL OR g1.profile_id = ?)
        ORDER BY g1.checked_at DESC, g1.rowid DESC
        LIMIT ?
        "#,
    )
    .bind(profile_id)
    .bind(profile_id)
    .bind(capped_limit)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(|row| IpHistoryEntry {
            id: row.get("id"),
            profile_id: row.get("profile_id"),
            profile_name: row.get("profile_name"),
            ip: row.get("ip"),
            country_code: row.get("country_code"),
            country_name: row.get("country_name"),
            city: row.get("city"),
            isp: row.get("isp"),
            fraud_score: row.get("fraud_score"),
            risk_level: row.get("risk_level"),
            scamalytics_score: row.try_get("scamalytics_score").ok().flatten(),
            is_proxy: row.get::<i64, _>("is_proxy") != 0,
            is_hosting: row.get::<i64, _>("is_hosting") != 0,
            is_mobile: row.get::<i64, _>("is_mobile") != 0,
            proxy_used: row.get::<i64, _>("proxy_used") != 0,
            proxy_id: row.get("proxy_id"),
            proxy_title: row.get("proxy_title"),
            source: row.get("source"),
            checked_at: row.get("checked_at"),
            seen_count: row.get("seen_count"),
        })
        .collect())
}

pub async fn clear_ip_history_in_db(
    pool: &SqlitePool,
    profile_id: Option<&str>,
) -> Result<(), String> {
    ensure_ip_history_table(pool).await?;
    if let Some(pid) = profile_id {
        sqlx::query("DELETE FROM guardian_ip_history WHERE profile_id = ?")
            .bind(pid)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        sqlx::query("DELETE FROM guardian_ip_history")
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn build_reqwest_client_for_upstream(
    upstream: Option<&UpstreamProxyConfig>,
    timeout_secs: u64,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .pool_idle_timeout(Duration::from_secs(15))
        .user_agent("Aether-Guardian/1.0.11");

    if let Some(cfg) = upstream {
        let scheme = match cfg.kind {
            UpstreamProxyType::Socks5 => "socks5h",
            UpstreamProxyType::Http => "http",
        };
        let proxy_url = format!("{}://{}:{}", scheme, cfg.host, cfg.port);
        let mut p = reqwest::Proxy::all(&proxy_url)
            .map_err(|e| format!("Invalid proxy config: {}", e))?;
        if let (Some(u), Some(pw)) = (&cfg.username, &cfg.password) {
            if !u.is_empty() {
                p = p.basic_auth(u, pw);
            }
        }
        builder = builder.proxy(p);
    } else {
        builder = builder.no_proxy();
    }

    builder
        .build()
        .map_err(|e| format!("Failed building HTTP inspect client: {}", e))
}

async fn fetch_quick_exit_ip(upstream: Option<&UpstreamProxyConfig>) -> Result<String, String> {
    #[derive(Deserialize)]
    struct IpifyResp {
        ip: String,
    }
    let client = build_reqwest_client_for_upstream(upstream, 6)?;
    let resp = client
        .get("https://api.ipify.org?format=json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let parsed: IpifyResp = resp.json().await.map_err(|e| e.to_string())?;
    Ok(parsed.ip)
}

#[derive(Debug, Clone)]
pub struct ProxyGeoContext {
    pub country_code: String,
    pub timezone: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct IpApiResp {
    status: String,
    #[allow(dead_code)]
    message: Option<String>,
    country: Option<String>,
    #[serde(rename = "countryCode")]
    country_code: Option<String>,
    #[serde(rename = "regionName")]
    region_name: Option<String>,
    city: Option<String>,
    timezone: Option<String>,
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
    isp: Option<String>,
    org: Option<String>,
    #[serde(rename = "as")]
    as_field: Option<String>,
    reverse: Option<String>,
    mobile: Option<bool>,
    proxy: Option<bool>,
    hosting: Option<bool>,
    query: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpWhoIsResp {
    success: Option<bool>,
    ip: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    region: Option<String>,
    city: Option<String>,
    #[serde(default)]
    latitude: Option<f64>,
    #[serde(default)]
    longitude: Option<f64>,
    connection: Option<IpWhoConn>,
    timezone: Option<IpWhoTz>,
}

pub fn default_accept_language_for_country(country_code: &str) -> Option<&'static str> {
    match country_code.trim().to_ascii_uppercase().as_str() {
        "PL" => Some("pl-PL,pl;q=0.9,en-US;q=0.8,en;q=0.7"),
        "US" => Some("en-US,en;q=0.9"),
        "GB" | "UK" => Some("en-GB,en;q=0.9,en-US;q=0.8"),
        "CA" => Some("en-CA,en;q=0.9,fr-CA;q=0.8"),
        "AU" => Some("en-AU,en;q=0.9"),
        "DE" => Some("de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7"),
        "AT" => Some("de-AT,de;q=0.9,en-US;q=0.8,en;q=0.7"),
        "CH" => Some("de-CH,de;q=0.9,fr-CH;q=0.8,en-US;q=0.7"),
        "FR" => Some("fr-FR,fr;q=0.9,en-US;q=0.8,en;q=0.7"),
        "BE" => Some("fr-BE,nl-BE;q=0.9,en-US;q=0.8"),
        "NL" => Some("nl-NL,nl;q=0.9,en-US;q=0.8,en;q=0.7"),
        "ES" => Some("es-ES,es;q=0.9,en-US;q=0.8,en;q=0.7"),
        "MX" => Some("es-MX,es;q=0.9,en-US;q=0.8"),
        "IT" => Some("it-IT,it;q=0.9,en-US;q=0.8,en;q=0.7"),
        "PT" => Some("pt-PT,pt;q=0.9,en-US;q=0.8"),
        "BR" => Some("pt-BR,pt;q=0.9,en-US;q=0.8"),
        "SE" => Some("sv-SE,sv;q=0.9,en-US;q=0.8"),
        "NO" => Some("nb-NO,nb;q=0.9,en-US;q=0.8"),
        "DK" => Some("da-DK,da;q=0.9,en-US;q=0.8"),
        "FI" => Some("fi-FI,fi;q=0.9,en-US;q=0.8"),
        "CZ" => Some("cs-CZ,cs;q=0.9,en-US;q=0.8"),
        "SK" => Some("sk-SK,sk;q=0.9,en-US;q=0.8"),
        "UA" => Some("uk-UA,uk;q=0.9,en-US;q=0.8"),
        "RO" => Some("ro-RO,ro;q=0.9,en-US;q=0.8"),
        "HU" => Some("hu-HU,hu;q=0.9,en-US;q=0.8"),
        "TR" => Some("tr-TR,tr;q=0.9,en-US;q=0.8"),
        "IE" => Some("en-IE,en;q=0.9,en-US;q=0.8"),
        "SG" => Some("en-SG,en;q=0.9,zh;q=0.8"),
        "JP" => Some("ja-JP,ja;q=0.9,en-US;q=0.8"),
        "KR" => Some("ko-KR,ko;q=0.9,en-US;q=0.8"),
        "AE" => Some("ar-AE,ar;q=0.9,en-US;q=0.8"),
        "IN" => Some("en-IN,en;q=0.9"),
        _ => None,
    }
}

/// Synchronizes runtime browser timezone, Accept-Language locale, and auto geolocation with
/// the real exit IP's geographic metadata so anti-bot systems never flag TZ/IP/locale mismatches.
pub fn align_fingerprint_to_proxy_geo(fp: &mut FingerprintConfig, geo: &ProxyGeoContext) {
    let tz = geo.timezone.trim();
    if !tz.is_empty() {
        fp.timezone = tz.to_string();
    }

    if fp.geolocation.mode == "auto" {
        if let (Some(lat), Some(lon)) = (geo.latitude, geo.longitude) {
            fp.geolocation = GeolocationConfig {
                mode: "manual".to_string(),
                latitude: Some(lat),
                longitude: Some(lon),
                accuracy: Some(50.0),
            };
        }
    }

    let cc = geo.country_code.trim().to_ascii_uppercase();
    if cc.len() == 2 && cc != "??" {
        let primary_tag = fp
            .language
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        if let Some(expected_lang) = default_accept_language_for_country(&cc) {
            let expected_prefix = expected_lang
                .split(',')
                .next()
                .unwrap_or("")
                .split('-')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let primary_lang_only = primary_tag.split('-').next().unwrap_or("");
            if primary_lang_only != expected_prefix
                || (expected_prefix == "en" && !primary_tag.ends_with(&cc.to_ascii_lowercase()))
            {
                fp.language = expected_lang.to_string();
            }
        } else if !primary_tag.starts_with("en") {
            fp.language = "en-US,en;q=0.9".to_string();
        }
    }
}

#[derive(Debug, Deserialize)]
struct GeoJsResp {
    ip: Option<String>,
    country_code: Option<String>,
    country: Option<String>,
    region: Option<String>,
    city: Option<String>,
    timezone: Option<String>,
    #[serde(default)]
    latitude: Option<String>,
    #[serde(default)]
    longitude: Option<String>,
    asn: Option<i64>,
    organization_name: Option<String>,
    organization: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpInfoResp {
    ip: Option<String>,
    city: Option<String>,
    region: Option<String>,
    country: Option<String>,
    loc: Option<String>,
    org: Option<String>,
    timezone: Option<String>,
    hostname: Option<String>,
}

async fn query_geo_with_client(client: &reqwest::Client) -> Option<ProxyGeoContext> {
    if let Ok(resp) = client
        .get("http://ip-api.com/json/?fields=status,countryCode,timezone,lat,lon")
        .send()
        .await
    {
        if let Ok(data) = resp.json::<IpApiResp>().await {
            if data.status == "success" {
                return Some(ProxyGeoContext {
                    country_code: data.country_code.unwrap_or_else(|| "??".to_string()),
                    timezone: data.timezone.unwrap_or_default(),
                    latitude: data.lat,
                    longitude: data.lon,
                });
            }
        }
    }

    if let Ok(resp) = client.get("https://get.geojs.io/v1/ip/geo.json").send().await {
        if let Ok(data) = resp.json::<GeoJsResp>().await {
            if let Some(cc) = data.country_code.filter(|c| !c.trim().is_empty()) {
                return Some(ProxyGeoContext {
                    country_code: cc,
                    timezone: data.timezone.unwrap_or_default(),
                    latitude: data.latitude.and_then(|s| s.parse::<f64>().ok()),
                    longitude: data.longitude.and_then(|s| s.parse::<f64>().ok()),
                });
            }
        }
    }

    if let Ok(resp) = client.get("https://ipinfo.io/json").send().await {
        if let Ok(data) = resp.json::<IpInfoResp>().await {
            if let Some(cc) = data.country.filter(|c| !c.trim().is_empty()) {
                let mut coords = data
                    .loc
                    .as_deref()
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|p| p.trim().parse::<f64>().ok());
                let lat = coords.next();
                let lon = coords.next();
                return Some(ProxyGeoContext {
                    country_code: cc,
                    timezone: data.timezone.unwrap_or_default(),
                    latitude: lat,
                    longitude: lon,
                });
            }
        }
    }

    if let Ok(resp) = client.get("https://ipwho.is/").send().await {
        if let Ok(data) = resp.json::<IpWhoIsResp>().await {
            if data.success.unwrap_or(false) {
                return Some(ProxyGeoContext {
                    country_code: data.country_code.unwrap_or_else(|| "??".to_string()),
                    timezone: data.timezone.and_then(|t| t.id).unwrap_or_default(),
                    latitude: data.latitude,
                    longitude: data.longitude,
                });
            }
        }
    }

    None
}

pub async fn resolve_proxy_geo_fast(upstream: &UpstreamProxyConfig) -> Option<ProxyGeoContext> {
    let client = build_reqwest_client_for_upstream(Some(upstream), 5).ok()?;
    tokio::time::timeout(Duration::from_secs(5), query_geo_with_client(&client))
        .await
        .ok()
        .flatten()
}

pub async fn resolve_https_proxy_geo_fast(
    proxy_url: &str,
    auth: Option<(&str, &str)>,
) -> Option<ProxyGeoContext> {
    let mut proxy = reqwest::Proxy::all(proxy_url).ok()?;
    if let Some((u, p)) = auth {
        if !u.is_empty() {
            proxy = proxy.basic_auth(u, p);
        }
    }
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(Duration::from_secs(5))
        .user_agent("Aether-Guardian/1.0.12")
        .build()
        .ok()?;
    tokio::time::timeout(Duration::from_secs(5), query_geo_with_client(&client))
        .await
        .ok()
        .flatten()
}

#[derive(Debug, Deserialize)]
struct IpWhoConn {
    asn: Option<i64>,
    org: Option<String>,
    isp: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpWhoTz {
    id: Option<String>,
}

pub fn compute_fraud_analytics(
    country_code: &str,
    ip_timezone: &str,
    isp: &str,
    org: &str,
    asn: &str,
    is_proxy: bool,
    is_hosting: bool,
    is_mobile: bool,
    proxy_used: bool,
    expected_country: &str,
    profile_timezone: &str,
) -> (i32, String, bool, bool, Vec<FraudFactor>) {
    let mut score: i32 = 5;
    let mut factors = Vec::new();

    if !proxy_used {
        score += 22;
        factors.push(FraudFactor {
            label: "No proxy attached (Direct Connection / Real IP)".to_string(),
            points: 22,
            severity: "warn".to_string(),
        });
    } else {
        factors.push(FraudFactor {
            label: "Traffic isolated via proxy tunnel + local Proxy Bridge".to_string(),
            points: 0,
            severity: "good".to_string(),
        });
    }

    if is_proxy {
        score += 32;
        factors.push(FraudFactor {
            label: "Proxy / VPN signature detected in threat-intel database".to_string(),
            points: 32,
            severity: "high".to_string(),
        });
    }

    if is_hosting {
        score += 26;
        factors.push(FraudFactor {
            label: "Hosting / Datacenter / VPS ASN (higher account ban risk)".to_string(),
            points: 26,
            severity: "high".to_string(),
        });
    }

    let combined_org = format!("{} {} {}", isp, org, asn).to_lowercase();
    const DATACENTER_KEYWORDS: &[&str] = &[
        "hetzner", "ovh", "digitalocean", "amazon", "aws", "google cloud", "microsoft azure",
        "contabo", "vultr", "linode", "akamai", "m247", "datacamp", "choopa", "scaleway",
        "oracle", "leaseweb", "packet", "upcloud", "stark", "serverius",
    ];
    if !is_hosting && DATACENTER_KEYWORDS.iter().any(|k| combined_org.contains(k)) {
        score += 20;
        factors.push(FraudFactor {
            label: "Cloud / datacenter infrastructure detected via ISP/ASN name".to_string(),
            points: 20,
            severity: "warn".to_string(),
        });
    }

    if is_mobile {
        score -= 5;
        factors.push(FraudFactor {
            label: "Mobile network (Carrier IP — high trust reputation)".to_string(),
            points: -5,
            severity: "good".to_string(),
        });
    }

    let exp = expected_country.trim().to_uppercase();
    let country_matches = exp == "ALL" || exp.is_empty() || country_code.eq_ignore_ascii_case(&exp);
    if !country_matches {
        score += 18;
        factors.push(FraudFactor {
            label: format!("Exit country mismatch: detected {} instead of expected {}", country_code, exp),
            points: 18,
            severity: "warn".to_string(),
        });
    } else if exp != "ALL" && !exp.is_empty() {
        factors.push(FraudFactor {
            label: format!("Exit country {} matches expected ({})", country_code, exp),
            points: 0,
            severity: "good".to_string(),
        });
    }

    let tz_matches = ip_timezone.is_empty() || ip_timezone.eq_ignore_ascii_case(profile_timezone);
    if !tz_matches {
        score += 14;
        factors.push(FraudFactor {
            label: format!(
                "Timezone mismatch: profile uses '{}', while IP resolves to '{}'",
                profile_timezone, ip_timezone
            ),
            points: 14,
            severity: "warn".to_string(),
        });
    } else if !ip_timezone.is_empty() {
        factors.push(FraudFactor {
            label: format!("Profile timezone ({}) matches IP location", ip_timezone),
            points: 0,
            severity: "good".to_string(),
        });
    }

    let clamped = score.clamp(0, 100);
    let risk_level = if clamped >= 60 {
        "high"
    } else if clamped >= 30 {
        "medium"
    } else {
        "clean"
    }
    .to_string();

    (clamped, risk_level, country_matches, tz_matches, factors)
}

fn strip_html_tags_and_entities(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_tag_inner<'a>(html: &'a str, marker: &str, close_tag: &str) -> Option<&'a str> {
    let start = html.find(marker)?;
    let rest = &html[start + marker.len()..];
    let gt_offset = rest.find('>')?;
    let body = &rest[gt_offset + 1..];
    let end = body.find(close_tag)?;
    Some(body[..end].trim())
}

fn extract_scamalytics_json_field(html: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    let idx = html.find(&needle)?;
    let rest = html[idx + needle.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    if let Some(after_quote) = rest.strip_prefix('"') {
        let end = after_quote.find('"')?;
        return Some(after_quote[..end].trim().to_string());
    }
    let end = rest.find([',', '\n', '}', '<']).unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
}

fn extract_scamalytics_table_rows(html: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut cursor = html;
    while let Some(tr_start) = cursor.find("<tr>") {
        let after_tr = &cursor[tr_start + 4..];
        let Some(tr_end) = after_tr.find("</tr>") else {
            break;
        };
        let row_html = &after_tr[..tr_end];
        cursor = &after_tr[tr_end + 5..];

        let Some(th_start) = row_html.find("<th") else {
            continue;
        };
        let th_rest = &row_html[th_start..];
        let Some(th_gt) = th_rest.find('>') else {
            continue;
        };
        let th_body = &th_rest[th_gt + 1..];
        let Some(th_close) = th_body.find("</th>") else {
            continue;
        };
        let key = strip_html_tags_and_entities(&th_body[..th_close]);
        if key.is_empty() {
            continue;
        }

        let td_area = &th_body[th_close + 5..];
        let Some(td_start) = td_area.find("<td") else {
            continue;
        };
        let td_rest = &td_area[td_start..];
        let Some(td_gt) = td_rest.find('>') else {
            continue;
        };
        let td_body = &td_rest[td_gt + 1..];
        let Some(td_close) = td_body.find("</td>") else {
            continue;
        };
        let val = strip_html_tags_and_entities(&td_body[..td_close]);
        if !val.is_empty() || !map.contains_key(&key) {
            map.insert(key, val);
        }
    }
    map
}

fn parse_yes_no_flag(rows: &HashMap<String, String>, key: &str) -> Option<bool> {
    let raw = rows.get(key)?.trim().to_ascii_lowercase();
    match raw.as_str() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

fn summarize_scamalytics_body(raw_body: &str) -> String {
    let clean = strip_html_tags_and_entities(raw_body);
    if clean.len() <= 320 {
        return clean;
    }
    let slice = &clean[..320];
    if let Some(dot) = slice.rfind(". ") {
        return clean[..=dot].trim().to_string();
    }
    format!("{}...", slice.trim_end())
}

pub fn parse_scamalytics_html(ip: &str, html: &str) -> Result<ScamalyticsReport, String> {
    let trimmed_ip = ip.trim();
    let url = format!("https://scamalytics.com/ip/{}", trimmed_ip);

    // 1. Score from `<div class="score">Fraud Score: 0</div>` or JSON preview `"score":"0"`
    let div_score = extract_tag_inner(html, "<div class=\"score\"", "</div>")
        .and_then(|s| s.rsplit(|c: char| !c.is_ascii_digit()).find(|tok| !tok.is_empty()))
        .and_then(|digits| digits.parse::<i32>().ok());
    let json_score = extract_scamalytics_json_field(html, "score")
        .and_then(|s| s.parse::<i32>().ok());
    let score = div_score.or(json_score).map(|n| n.clamp(0, 100));

    // 2. Risk label from `<div class="panel_title ...">Low Risk</div>` or `"risk":"low"`
    let div_risk = extract_tag_inner(html, "<div class=\"panel_title", "</div>")
        .map(strip_html_tags_and_entities)
        .filter(|s| !s.is_empty());
    let json_risk = extract_scamalytics_json_field(html, "risk").filter(|s| !s.is_empty());
    let risk = match (div_risk, json_risk) {
        (Some(title), _) => title,
        (None, Some(r)) => match r.to_ascii_lowercase().as_str() {
            "very low" | "very_low" => "Very Low Risk".to_string(),
            "low" => "Low Risk".to_string(),
            "medium" => "Medium Risk".to_string(),
            "high" => "High Risk".to_string(),
            "very high" | "very_high" => "Very High Risk".to_string(),
            _ => r,
        },
        (None, None) => String::new(),
    };

    if score.is_none() && risk.is_empty() {
        return Err("Scamalytics response did not contain IP Fraud Score telemetry".to_string());
    }

    let is_blacklisted_external = extract_scamalytics_json_field(html, "is_blacklisted_external")
        .and_then(|v| match v.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        });

    let summary = extract_tag_inner(html, "<div class=\"panel_body\"", "</div>")
        .map(summarize_scamalytics_body)
        .unwrap_or_default();

    let rows = extract_scamalytics_table_rows(html);
    let mut blacklists = Vec::new();
    for bl in ["Firehol", "IP2ProxyLite", "IPsum", "Spamhaus", "X4Bnet Spambot"] {
        if parse_yes_no_flag(&rows, bl) == Some(true) {
            blacklists.push(bl.to_string());
        }
    }

    Ok(ScamalyticsReport {
        score,
        risk: if risk.is_empty() {
            score
                .map(|s| {
                    if s >= 75 {
                        "Very High Risk".to_string()
                    } else if s >= 50 {
                        "High Risk".to_string()
                    } else if s >= 25 {
                        "Medium Risk".to_string()
                    } else {
                        "Low Risk".to_string()
                    }
                })
                .unwrap_or_else(|| "Unknown".to_string())
        } else {
            risk
        },
        url,
        summary,
        is_blacklisted_external,
        datacenter: parse_yes_no_flag(&rows, "Datacenter"),
        anonymizing_vpn: parse_yes_no_flag(&rows, "Anonymizing VPN"),
        tor_exit_node: parse_yes_no_flag(&rows, "Tor Exit Node"),
        server: parse_yes_no_flag(&rows, "Server"),
        public_proxy: parse_yes_no_flag(&rows, "Public Proxy"),
        web_proxy: parse_yes_no_flag(&rows, "Web Proxy"),
        residential_proxy: parse_yes_no_flag(&rows, "Residential Proxy"),
        blacklists,
        fetched_ok: true,
        error: None,
    })
}

async fn fetch_scamalytics_report(ip: &str) -> ScamalyticsReport {
    let trimmed = ip.trim();
    let url = format!("https://scamalytics.com/ip/{}", trimmed);
    if trimmed.is_empty() || trimmed == "Offline / Timeout" || trimmed == "Unknown" {
        return ScamalyticsReport {
            url,
            error: Some("No valid IP available for Scamalytics lookup".to_string()),
            ..Default::default()
        };
    }

    let client = match reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(7))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36")
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return ScamalyticsReport {
                url,
                error: Some(format!("HTTP client build failed: {}", e)),
                ..Default::default()
            };
        }
    };

    let resp = match client
        .get(&url)
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return ScamalyticsReport {
                url,
                error: Some(format!("Scamalytics lookup failed: {}", e)),
                ..Default::default()
            };
        }
    };

    if !resp.status().is_success() {
        return ScamalyticsReport {
            url,
            error: Some(format!("Scamalytics returned HTTP {}", resp.status())),
            ..Default::default()
        };
    }

    let html = match resp.text().await {
        Ok(text) => text,
        Err(e) => {
            return ScamalyticsReport {
                url,
                error: Some(format!("Failed reading Scamalytics body: {}", e)),
                ..Default::default()
            };
        }
    };

    match parse_scamalytics_html(trimmed, &html) {
        Ok(report) => report,
        Err(err) => ScamalyticsReport {
            url,
            error: Some(err),
            ..Default::default()
        },
    }
}

async fn finalize_with_scamalytics(report: &mut IpCheckReport) {
    let scam = fetch_scamalytics_report(&report.ip).await;
    if let Some(scam_score) = scam.score {
        report.scamalytics_score = Some(scam_score);
        let delta = (scam_score - report.fraud_score).max(0);
        let sev = if scam_score >= 60 {
            "high"
        } else if scam_score >= 25 {
            "warn"
        } else {
            "good"
        };
        report.factors.push(FraudFactor {
            label: format!("Scamalytics IP Fraud Score: {}/100 ({})", scam_score, scam.risk),
            points: if delta > 0 { delta } else { scam_score },
            severity: sev.to_string(),
        });

        if scam.anonymizing_vpn == Some(true) {
            report.is_proxy = true;
            report.factors.push(FraudFactor {
                label: "Scamalytics detected Anonymizing VPN".to_string(),
                points: 0,
                severity: "high".to_string(),
            });
        }
        if scam.residential_proxy == Some(true) {
            report.is_proxy = true;
            report.factors.push(FraudFactor {
                label: "Scamalytics flagged Residential Proxy infrastructure".to_string(),
                points: 0,
                severity: "warn".to_string(),
            });
        }
        if scam.public_proxy == Some(true) || scam.web_proxy == Some(true) {
            report.is_proxy = true;
            report.factors.push(FraudFactor {
                label: "Scamalytics detected Public / Web Proxy".to_string(),
                points: 0,
                severity: "high".to_string(),
            });
        }
        if scam.tor_exit_node == Some(true) {
            report.is_proxy = true;
            report.factors.push(FraudFactor {
                label: "Scamalytics detected Tor Exit Node".to_string(),
                points: 0,
                severity: "high".to_string(),
            });
        }
        if !scam.blacklists.is_empty() {
            report.factors.push(FraudFactor {
                label: format!("Scamalytics Blacklists matched: {}", scam.blacklists.join(", ")),
                points: 0,
                severity: "high".to_string(),
            });
        }
        if scam.datacenter == Some(true) {
            report.is_hosting = true;
        }

        if scam_score > report.fraud_score {
            report.fraud_score = scam_score;
            report.risk_level = if report.fraud_score >= 60 {
                "high".to_string()
            } else if report.fraud_score >= 30 {
                "medium".to_string()
            } else {
                "clean".to_string()
            };
        }
    }
    report.scamalytics = Some(scam);
}

#[allow(clippy::too_many_arguments)]
async fn finalize_ip_report(
    ip: String,
    country_code: String,
    country_name: String,
    region: String,
    city: String,
    timezone: String,
    isp: String,
    org: String,
    asn: String,
    reverse_dns: String,
    is_proxy: bool,
    is_hosting: bool,
    is_mobile: bool,
    proxy_used: bool,
    proxy_id: Option<String>,
    proxy_title: String,
    has_rotation_url: bool,
    settings: &GuardianSettings,
    fp: &FingerprintConfig,
) -> IpCheckReport {
    let (score, risk_level, country_ok, tz_ok, factors) = compute_fraud_analytics(
        &country_code,
        &timezone,
        &isp,
        &org,
        &asn,
        is_proxy,
        is_hosting,
        is_mobile,
        proxy_used,
        &settings.expected_country,
        &fp.timezone,
    );

    let mut report = IpCheckReport {
        ip,
        country_code,
        country_name,
        region,
        city,
        timezone,
        isp,
        org,
        asn,
        reverse_dns,
        is_proxy,
        is_hosting,
        is_mobile,
        fraud_score: score,
        risk_level,
        scamalytics_score: None,
        scamalytics: None,
        expected_country: settings.expected_country.clone(),
        country_matches_expected: country_ok,
        profile_timezone: fp.timezone.clone(),
        timezone_matches_profile: tz_ok,
        proxy_used,
        proxy_id,
        proxy_title,
        has_rotation_url,
        checked_at: Utc::now().to_rfc3339(),
        factors,
        error: None,
    };
    finalize_with_scamalytics(&mut report).await;
    report
}

async fn inspect_ip_and_fraud(
    upstream: Option<&UpstreamProxyConfig>,
    proxy_meta: Option<&GuardianProxyMeta>,
    fp: &FingerprintConfig,
    settings: &GuardianSettings,
) -> IpCheckReport {
    let proxy_used = upstream.is_some();
    let proxy_title = proxy_meta
        .map(|m| m.title.clone())
        .unwrap_or_else(|| "Direct Connection (No Proxy)".to_string());
    let proxy_id = proxy_meta.map(|m| m.proxy_id.clone());
    let has_rotation_url = proxy_meta
        .and_then(|m| m.rotation_url.as_ref())
        .is_some_and(|u| !u.trim().is_empty());

    let client = match build_reqwest_client_for_upstream(upstream, 10) {
        Ok(c) => c,
        Err(err) => {
            return error_report(
                err,
                proxy_used,
                proxy_id,
                proxy_title,
                has_rotation_url,
                settings,
                fp,
            );
        }
    };

    // Primary: ip-api.com (rich proxy/hosting/mobile/reverse/asn intelligence)
    if let Ok(resp) = client
        .get("http://ip-api.com/json/?fields=status,message,country,countryCode,regionName,city,timezone,isp,org,as,reverse,mobile,proxy,hosting,query")
        .send()
        .await
    {
        if let Ok(data) = resp.json::<IpApiResp>().await {
            if data.status == "success" {
                return finalize_ip_report(
                    data.query.unwrap_or_else(|| "Unknown".to_string()),
                    data.country_code.unwrap_or_else(|| "??".to_string()),
                    data.country.unwrap_or_else(|| "Unknown".to_string()),
                    data.region_name.unwrap_or_default(),
                    data.city.unwrap_or_default(),
                    data.timezone.unwrap_or_default(),
                    data.isp.unwrap_or_default(),
                    data.org.unwrap_or_default(),
                    data.as_field.unwrap_or_default(),
                    data.reverse.unwrap_or_default(),
                    data.proxy.unwrap_or(false),
                    data.hosting.unwrap_or(false),
                    data.mobile.unwrap_or(false),
                    proxy_used,
                    proxy_id,
                    proxy_title,
                    has_rotation_url,
                    settings,
                    fp,
                )
                .await;
            }
        }
    }

    // Secondary fallback: geojs.io (high rate limit CDN fallback for shared proxies)
    if let Ok(resp) = client.get("https://get.geojs.io/v1/ip/geo.json").send().await {
        if let Ok(data) = resp.json::<GeoJsResp>().await {
            if let Some(ip_str) = data.ip.filter(|s| !s.trim().is_empty()) {
                let org = data.organization_name.clone().unwrap_or_default();
                let isp = data.organization.clone().unwrap_or_else(|| org.clone());
                let asn = data.asn.map(|a| format!("AS{}", a)).unwrap_or_default();
                return finalize_ip_report(
                    ip_str,
                    data.country_code.unwrap_or_else(|| "??".to_string()),
                    data.country.unwrap_or_else(|| "Unknown".to_string()),
                    data.region.unwrap_or_default(),
                    data.city.unwrap_or_default(),
                    data.timezone.unwrap_or_default(),
                    isp,
                    org,
                    asn,
                    String::new(),
                    false,
                    false,
                    false,
                    proxy_used,
                    proxy_id,
                    proxy_title,
                    has_rotation_url,
                    settings,
                    fp,
                )
                .await;
            }
        }
    }

    // Tertiary fallback: ipinfo.io
    if let Ok(resp) = client.get("https://ipinfo.io/json").send().await {
        if let Ok(data) = resp.json::<IpInfoResp>().await {
            if let Some(ip_str) = data.ip.filter(|s| !s.trim().is_empty()) {
                let cc = data.country.unwrap_or_else(|| "??".to_string());
                let org_raw = data.org.unwrap_or_default();
                let asn = org_raw
                    .split_whitespace()
                    .next()
                    .filter(|s| s.starts_with("AS"))
                    .unwrap_or("")
                    .to_string();
                return finalize_ip_report(
                    ip_str,
                    cc.clone(),
                    cc,
                    data.region.unwrap_or_default(),
                    data.city.unwrap_or_default(),
                    data.timezone.unwrap_or_default(),
                    org_raw.clone(),
                    org_raw,
                    asn,
                    data.hostname.unwrap_or_default(),
                    false,
                    false,
                    false,
                    proxy_used,
                    proxy_id,
                    proxy_title,
                    has_rotation_url,
                    settings,
                    fp,
                )
                .await;
            }
        }
    }

    // Quaternary fallback: ipwho.is
    if let Ok(resp) = client.get("https://ipwho.is/").send().await {
        if let Ok(data) = resp.json::<IpWhoIsResp>().await {
            if data.success.unwrap_or(false) {
                let conn = data.connection;
                return finalize_ip_report(
                    data.ip.unwrap_or_else(|| "Unknown".to_string()),
                    data.country_code.unwrap_or_else(|| "??".to_string()),
                    data.country.unwrap_or_else(|| "Unknown".to_string()),
                    data.region.unwrap_or_default(),
                    data.city.unwrap_or_default(),
                    data.timezone.and_then(|t| t.id).unwrap_or_default(),
                    conn.as_ref().and_then(|c| c.isp.clone()).unwrap_or_default(),
                    conn.as_ref().and_then(|c| c.org.clone()).unwrap_or_default(),
                    conn.as_ref()
                        .and_then(|c| c.asn)
                        .map(|a| format!("AS{}", a))
                        .unwrap_or_default(),
                    String::new(),
                    false,
                    false,
                    false,
                    proxy_used,
                    proxy_id,
                    proxy_title,
                    has_rotation_url,
                    settings,
                    fp,
                )
                .await;
            }
        }
    }

    error_report(
        "Failed to reach IP check API via the selected proxy (verify proxy health or click Refresh Proxy)".to_string(),
        proxy_used,
        proxy_id,
        proxy_title,
        has_rotation_url,
        settings,
        fp,
    )
}

fn error_report(
    err: String,
    proxy_used: bool,
    proxy_id: Option<String>,
    proxy_title: String,
    has_rotation_url: bool,
    settings: &GuardianSettings,
    fp: &FingerprintConfig,
) -> IpCheckReport {
    IpCheckReport {
        ip: "Offline / Timeout".to_string(),
        country_code: "??".to_string(),
        country_name: "Disconnected".to_string(),
        region: String::new(),
        city: String::new(),
        timezone: String::new(),
        isp: "Proxy connection error".to_string(),
        org: String::new(),
        asn: String::new(),
        reverse_dns: String::new(),
        is_proxy: false,
        is_hosting: false,
        is_mobile: false,
        fraud_score: 100,
        risk_level: "high".to_string(),
        scamalytics_score: None,
        scamalytics: None,
        expected_country: settings.expected_country.clone(),
        country_matches_expected: false,
        profile_timezone: fp.timezone.clone(),
        timezone_matches_profile: false,
        proxy_used,
        proxy_id,
        proxy_title,
        has_rotation_url,
        checked_at: Utc::now().to_rfc3339(),
        factors: vec![FraudFactor {
            label: err.clone(),
            points: 100,
            severity: "high".to_string(),
        }],
        error: Some(err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileQuery {
    profile_id: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RefreshProxyBody {
    new_proxy_id: Option<String>,
}

async fn handle_api_check(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
) -> impl IntoResponse {
    let settings = svc.settings.read().await.clone();
    let (upstream_opt, proxy_meta, fp, profile_name) = {
        let map = svc.sessions.lock().await;
        let Some(sess) = map.get(&q.profile_id) else {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "Session not found" })),
            )
                .into_response();
        };
        let upstream = match &sess.shared_cfg {
            Some(arc_cfg) => arc_cfg.read().await.clone(),
            None => None,
        };
        (
            upstream,
            sess.proxy_meta.clone(),
            sess.fp.clone(),
            sess.profile_name.clone(),
        )
    };

    let report = inspect_ip_and_fraud(upstream_opt.as_ref(), proxy_meta.as_ref(), &fp, &settings).await;

    {
        let mut map = svc.sessions.lock().await;
        if let Some(sess) = map.get_mut(&q.profile_id) {
            if sess.baseline_ip.is_none() && report.error.is_none() {
                sess.baseline_ip = Some(report.clone());
            }
            sess.latest_ip = Some(report.clone());
        }
    }

    if report.error.is_none() {
        let _ = record_ip_history_entry(&svc.pool, &q.profile_id, &profile_name, &report, "check").await;
    }

    (StatusCode::OK, Json(serde_json::to_value(report).unwrap())).into_response()
}

async fn handle_api_refresh_proxy(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
    body: Option<Json<RefreshProxyBody>>,
) -> impl IntoResponse {
    let req_body = body.map(|b| b.0).unwrap_or_default();

    // Mark refreshing so background monitor doesn't raise a false alert mid-rotation
    let (shared_cfg_opt, epoch_opt, mut proxy_meta, fp, profile_name) = {
        let mut map = svc.sessions.lock().await;
        let Some(sess) = map.get_mut(&q.profile_id) else {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "Session not found" })),
            )
                .into_response();
        };
        sess.is_refreshing = true;
        (
            sess.shared_cfg.clone(),
            sess.epoch.clone(),
            sess.proxy_meta.clone(),
            sess.fp.clone(),
            sess.profile_name.clone(),
        )
    };

    // If user picked a different proxy from dropdown, load it from SQLite and hot-swap
    if let Some(new_pid) = req_body.new_proxy_id.filter(|s| !s.trim().is_empty()) {
        if let Ok(proxies) = load_all_proxies_from_db(&svc.pool).await {
            if let Some(p) = proxies.into_iter().find(|px| px.id == new_pid) {
                let kind = match p.protocol {
                    ProxyProtocol::Socks5 => UpstreamProxyType::Socks5,
                    _ => UpstreamProxyType::Http,
                };
                let new_cfg = UpstreamProxyConfig {
                    kind,
                    host: p.host.clone(),
                    port: p.port,
                    username: p.username.clone().filter(|u| !u.trim().is_empty()),
                    password: p.password.clone().filter(|pw| !pw.trim().is_empty()),
                };
                if let Some(ref shared_cfg) = shared_cfg_opt {
                    *shared_cfg.write().await = Some(new_cfg);
                }
                proxy_meta = Some(GuardianProxyMeta {
                    proxy_id: p.id.clone(),
                    title: p.title.clone(),
                    rotation_url: p.rotation_url.clone(),
                });
                let _ = sqlx::query("UPDATE profiles SET proxy_id = ?, updated_at = ? WHERE id = ?")
                    .bind(&p.id)
                    .bind(Utc::now().to_rfc3339())
                    .bind(&q.profile_id)
                    .execute(&svc.pool)
                    .await;
            }
        }
    } else if let Some(ref meta) = proxy_meta {
        // Trigger upstream proxy rotation link if configured on the active proxy
        if let Some(ref rot_url) = meta.rotation_url {
            let trimmed = rot_url.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                if let Ok(direct) = reqwest::Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(8))
                    .build()
                {
                    let _ = direct.get(trimmed).send().await;
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                }
            }
        }
    }

    // Drop any cached connections in local proxy bridge so next request gets fresh IP
    if let Some(ref ep) = epoch_opt {
        ep.bump();
    }

    let upstream_opt = match &shared_cfg_opt {
        Some(arc_cfg) => arc_cfg.read().await.clone(),
        None => None,
    };
    let settings = svc.settings.read().await.clone();
    let mut report = inspect_ip_and_fraud(upstream_opt.as_ref(), proxy_meta.as_ref(), &fp, &settings).await;

    let mut updated_fp: Option<FingerprintConfig> = None;
    let mut cdp_to_sync: Option<CdpCommandSender> = None;
    if report.error.is_none() && report.proxy_used && !report.timezone.trim().is_empty() {
        let mut aligned = fp.clone();
        align_fingerprint_to_proxy_geo(
            &mut aligned,
            &ProxyGeoContext {
                country_code: report.country_code.clone(),
                timezone: report.timezone.clone(),
                latitude: None,
                longitude: None,
            },
        );
        if aligned.timezone != report.profile_timezone || aligned.language != fp.language {
            let (score, risk_level, country_ok, tz_ok, factors) = compute_fraud_analytics(
                &report.country_code,
                &report.timezone,
                &report.isp,
                &report.org,
                &report.asn,
                report.is_proxy,
                report.is_hosting,
                report.is_mobile,
                report.proxy_used,
                &settings.expected_country,
                &aligned.timezone,
            );
            report.profile_timezone = aligned.timezone.clone();
            report.timezone_matches_profile = tz_ok;
            report.country_matches_expected = country_ok;
            report.fraud_score = score;
            report.risk_level = risk_level;
            report.factors = factors;
            updated_fp = Some(aligned);
        }
    }

    {
        let mut map = svc.sessions.lock().await;
        if let Some(sess) = map.get_mut(&q.profile_id) {
            sess.proxy_meta = proxy_meta;
            if let Some(ref next_fp) = updated_fp {
                sess.fp = next_fp.clone();
                cdp_to_sync = Some(sess.cdp_sender.clone());
            }
            sess.latest_ip = Some(report.clone());
            if report.error.is_none() {
                sess.baseline_ip = Some(report.clone());
            }
            sess.pending_change = None;
            sess.is_refreshing = false;
        }
    }

    if let (Some(sender), Some(next_fp)) = (cdp_to_sync, updated_fp) {
        sender.update_geo(next_fp);
    }

    if report.error.is_none() {
        let _ = record_ip_history_entry(&svc.pool, &q.profile_id, &profile_name, &report, "refresh").await;
    }

    (StatusCode::OK, Json(serde_json::to_value(report).unwrap())).into_response()
}

async fn handle_api_proxies(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
) -> impl IntoResponse {
    let active_proxy_id = {
        let map = svc.sessions.lock().await;
        map.get(&q.profile_id)
            .and_then(|s| s.proxy_meta.as_ref().map(|m| m.proxy_id.clone()))
    };
    let proxies = load_all_proxies_from_db(&svc.pool).await.unwrap_or_default();
    let compact: Vec<serde_json::Value> = proxies
        .into_iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id,
                "title": p.title,
                "protocol": p.protocol,
                "host": p.host,
                "port": p.port,
                "countryCode": p.country_code,
                "exitIp": p.exit_ip,
                "hasRotationUrl": p.rotation_url.as_ref().is_some_and(|r| !r.trim().is_empty()),
                "isCurrent": active_proxy_id.as_deref() == Some(p.id.as_str()),
            })
        })
        .collect();
    Json(serde_json::json!({ "proxies": compact }))
}

async fn handle_api_ip_state(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
) -> impl IntoResponse {
    let expected = svc.settings.read().await.expected_country.clone();
    let map = svc.sessions.lock().await;
    if let Some(sess) = map.get(&q.profile_id) {
        Json(IpStateResponse {
            pending_change: sess.pending_change.clone(),
            expected_country: expected,
            latest_ip: sess.latest_ip.clone(),
        })
        .into_response()
    } else {
        Json(IpStateResponse {
            pending_change: None,
            expected_country: expected,
            latest_ip: None,
        })
        .into_response()
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct IpHistoryQuery {
    profile_id: Option<String>,
    scope: Option<String>,
    limit: Option<i64>,
}

async fn handle_api_ip_history(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<IpHistoryQuery>,
) -> impl IntoResponse {
    let filter_profile = match q.scope.as_deref() {
        Some("profile") => q.profile_id.as_deref().filter(|s| !s.trim().is_empty()),
        _ => None,
    };
    let limit = q.limit.unwrap_or(30);
    match load_ip_history_from_db(&svc.pool, filter_profile, limit).await {
        Ok(entries) => Json(serde_json::json!({
            "entries": entries,
            "scope": if filter_profile.is_some() { "profile" } else { "all" }
        }))
        .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn handle_api_ip_history_clear(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<IpHistoryQuery>,
) -> impl IntoResponse {
    let filter_profile = match q.scope.as_deref() {
        Some("profile") => q.profile_id.as_deref().filter(|s| !s.trim().is_empty()),
        _ => None,
    };
    match clear_ip_history_in_db(&svc.pool, filter_profile).await {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn handle_api_confirm_ip_change(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
) -> impl IntoResponse {
    let expected = svc.settings.read().await.expected_country.clone();
    let mut map = svc.sessions.lock().await;
    if let Some(sess) = map.get_mut(&q.profile_id) {
        if let Some(ref mut pending) = sess.pending_change {
            pending.confirmed = true;
            sess.baseline_ip = Some(pending.new_report.clone());
            sess.latest_ip = Some(pending.new_report.clone());
        }
        Json(IpStateResponse {
            pending_change: sess.pending_change.clone(),
            expected_country: expected,
            latest_ip: sess.latest_ip.clone(),
        })
        .into_response()
    } else {
        (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "Session not found" }))).into_response()
    }
}

async fn handle_api_simulate_ip_change(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
) -> impl IntoResponse {
    let settings = svc.settings.read().await.clone();
    let tab_url = format!(
        "http://127.0.0.1:{}/ip-changed?profileId={}",
        svc.port, q.profile_id
    );

    let cdp_sender_opt = {
        let mut map = svc.sessions.lock().await;
        let Some(sess) = map.get_mut(&q.profile_id) else {
            return (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "Session not found" }))).into_response();
        };

        let old_rep = sess
            .latest_ip
            .clone()
            .unwrap_or_else(|| IpCheckReport {
                ip: "83.22.14.101".to_string(),
                country_code: "PL".to_string(),
                country_name: "Poland".to_string(),
                region: "Mazowieckie".to_string(),
                city: "Warsaw".to_string(),
                timezone: "Europe/Warsaw".to_string(),
                isp: "Orange Polska S.A.".to_string(),
                org: "Orange".to_string(),
                asn: "AS5617".to_string(),
                reverse_dns: String::new(),
                is_proxy: false,
                is_hosting: false,
                is_mobile: false,
                fraud_score: 5,
                risk_level: "clean".to_string(),
                scamalytics_score: Some(2),
                scamalytics: Some(ScamalyticsReport {
                    score: Some(2),
                    risk: "Low Risk".to_string(),
                    url: "https://scamalytics.com/ip/83.22.14.101".to_string(),
                    summary: "Simulated residential ISP baseline IP with minimal web fraud activity.".to_string(),
                    is_blacklisted_external: Some(false),
                    datacenter: Some(false),
                    anonymizing_vpn: Some(false),
                    tor_exit_node: Some(false),
                    server: Some(false),
                    public_proxy: Some(false),
                    web_proxy: Some(false),
                    residential_proxy: Some(false),
                    blacklists: vec![],
                    fetched_ok: true,
                    error: None,
                }),
                expected_country: settings.expected_country.clone(),
                country_matches_expected: true,
                profile_timezone: sess.fp.timezone.clone(),
                timezone_matches_profile: true,
                proxy_used: true,
                proxy_id: sess.proxy_meta.as_ref().map(|m| m.proxy_id.clone()),
                proxy_title: sess.proxy_meta.as_ref().map(|m| m.title.clone()).unwrap_or_else(|| "Proxy".to_string()),
                has_rotation_url: false,
                checked_at: Utc::now().to_rfc3339(),
                factors: vec![],
                error: None,
            });

        let (score, risk_level, country_ok, tz_ok, mut factors) = compute_fraud_analytics(
            "DE",
            "Europe/Berlin",
            "Hetzner Online GmbH",
            "Hetzner",
            "AS24940",
            true,
            true,
            false,
            true,
            &settings.expected_country,
            &sess.fp.timezone,
        );
        factors.push(FraudFactor {
            label: "Scamalytics IP Fraud Score: 74/100 (High Risk)".to_string(),
            points: 74,
            severity: "high".to_string(),
        });

        let new_rep = IpCheckReport {
            ip: "185.199.108.42".to_string(),
            country_code: "DE".to_string(),
            country_name: "Germany".to_string(),
            region: "Bavaria".to_string(),
            city: "Nuremberg".to_string(),
            timezone: "Europe/Berlin".to_string(),
            isp: "Hetzner Online GmbH".to_string(),
            org: "Hetzner".to_string(),
            asn: "AS24940".to_string(),
            reverse_dns: "static.42.108.199.185.clients.your-server.de".to_string(),
            is_proxy: true,
            is_hosting: true,
            is_mobile: false,
            fraud_score: score.max(74),
            risk_level,
            scamalytics_score: Some(74),
            scamalytics: Some(ScamalyticsReport {
                score: Some(74),
                risk: "High Risk".to_string(),
                url: "https://scamalytics.com/ip/185.199.108.42".to_string(),
                summary: "Simulated datacenter IP change alert flagged as commercial hosting / anonymizing proxy.".to_string(),
                is_blacklisted_external: Some(false),
                datacenter: Some(true),
                anonymizing_vpn: Some(true),
                tor_exit_node: Some(false),
                server: Some(true),
                public_proxy: Some(false),
                web_proxy: Some(false),
                residential_proxy: Some(false),
                blacklists: vec![],
                fetched_ok: true,
                error: None,
            }),
            expected_country: settings.expected_country.clone(),
            country_matches_expected: country_ok,
            profile_timezone: sess.fp.timezone.clone(),
            timezone_matches_profile: tz_ok,
            proxy_used: old_rep.proxy_used,
            proxy_id: old_rep.proxy_id.clone(),
            proxy_title: old_rep.proxy_title.clone(),
            has_rotation_url: old_rep.has_rotation_url,
            checked_at: Utc::now().to_rfc3339(),
            factors,
            error: None,
        };

        let alert = IpChangeAlert {
            alert_id: Uuid::new_v4().to_string(),
            old_report: old_rep,
            new_report: new_rep.clone(),
            confirmed: false,
            timestamp: Utc::now().to_rfc3339(),
        };

        sess.latest_ip = Some(new_rep);
        sess.pending_change = Some(alert);
        Some(sess.cdp_sender.clone())
    };

    if let Some(cdp) = cdp_sender_opt {
        cdp.open_tab(&tab_url);
    }

    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn load_all_proxies_from_db(pool: &SqlitePool) -> Result<Vec<Proxy>, String> {
    let rows = sqlx::query(
        r#"
        SELECT id, title, protocol, host, port, username, password, rotation_url,
               status, latency_ms, exit_ip, country_code, country_name,
               last_checked_at, error_message, tags, created_at, updated_at
        FROM proxies
        ORDER BY created_at DESC
        "#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    let mut proxies = Vec::with_capacity(rows.len());
    for row in rows {
        let proto_str: String = row.get("protocol");
        let protocol = match proto_str.to_lowercase().as_str() {
            "https" => ProxyProtocol::Https,
            "socks5" => ProxyProtocol::Socks5,
            _ => ProxyProtocol::Http,
        };
        let status_str: String = row.get("status");
        let status = match status_str.as_str() {
            "active" => ProxyStatus::Active,
            "failed" => ProxyStatus::Failed,
            "testing" => ProxyStatus::Testing,
            _ => ProxyStatus::Untested,
        };
        let tags_str: String = row.get("tags");
        proxies.push(Proxy {
            id: row.get("id"),
            title: row.get("title"),
            protocol,
            host: row.get("host"),
            port: row.get::<i64, _>("port") as u16,
            username: row.get("username"),
            password: row.get("password"),
            rotation_url: row.get("rotation_url"),
            status,
            latency_ms: row.get::<Option<i64>, _>("latency_ms").map(|l| l as u64),
            exit_ip: row.get("exit_ip"),
            country_code: row.get("country_code"),
            country_name: row.get("country_name"),
            last_checked_at: row.get("last_checked_at"),
            error_message: row.get("error_message"),
            tags: serde_json::from_str(&tags_str).unwrap_or_default(),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        });
    }
    Ok(proxies)
}

async fn handle_start_page(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
) -> impl IntoResponse {
    let (profile_name, expected_country, fp) = {
        let expected = svc.settings.read().await.expected_country.clone();
        let map = svc.sessions.lock().await;
        if let Some(s) = map.get(&q.profile_id) {
            (s.profile_name.clone(), expected, s.fp.clone())
        } else {
            ("Aether Profile".to_string(), expected, FingerprintConfig::default())
        }
    };

    let html = render_start_html(&q.profile_id, &profile_name, &expected_country, &fp);
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], Html(html))
}

async fn handle_ip_changed_page(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
) -> impl IntoResponse {
    let html = render_ip_changed_html(&q.profile_id, svc.port);
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], Html(html))
}

fn render_start_html(
    profile_id: &str,
    profile_name: &str,
    expected_country: &str,
    fp: &FingerprintConfig,
) -> String {
    let pid_json = serde_json::to_string(profile_id).unwrap_or_else(|_| "\"\"".to_string());
    let pname_escaped = html_escape(profile_name);
    let exp_escaped = html_escape(expected_country);
    let tz_escaped = html_escape(&fp.timezone);

    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Aether Guardian — {pname_escaped}</title>
  <style>
    :root {{
      --bg: #080808;
      --surface: #0d0d0d;
      --surface-2: #141414;
      --surface-hover: #1a1a1a;
      --border: #1f1f1f;
      --border-strong: #2e2e2e;
      --fg: #fafafa;
      --fg-secondary: #a1a1aa;
      --fg-muted: #71717a;
      --mono: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      --sans: "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    }}
    * {{ box-sizing: border-box; margin: 0; padding: 0; }}
    html, body {{
      background-color: var(--bg);
      color: var(--fg);
      font-family: var(--sans);
      -webkit-font-smoothing: antialiased;
      min-height: 100vh;
    }}
    body {{
      padding: 36px 24px 48px;
    }}
    .shell {{
      max-width: 960px;
      margin: 0 auto;
      display: flex;
      flex-direction: column;
      gap: 20px;
      animation: enter 0.24s cubic-bezier(0.16, 1, 0.3, 1);
    }}
    @keyframes enter {{
      from {{ opacity: 0; transform: translateY(6px); }}
      to {{ opacity: 1; transform: translateY(0); }}
    }}
    @keyframes spin {{
      to {{ transform: rotate(360deg); }}
    }}
    .spin {{ animation: spin 0.75s linear infinite; }}
    svg.lucide {{
      width: 14px;
      height: 14px;
      stroke: currentColor;
      stroke-width: 1.8;
      stroke-linecap: round;
      stroke-linejoin: round;
      fill: none;
      flex-shrink: 0;
    }}

    /* Header bar */
    .header {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 16px;
      flex-wrap: wrap;
      padding-bottom: 18px;
      border-bottom: 1px solid var(--border);
    }}
    .identity {{
      display: flex;
      align-items: center;
      gap: 12px;
    }}
    .mark {{
      width: 34px;
      height: 34px;
      border: 1px solid var(--border-strong);
      background: var(--surface-2);
      border-radius: 7px;
      display: flex;
      align-items: center;
      justify-content: center;
      color: var(--fg);
    }}
    .title-group h1 {{
      font-size: 13px;
      font-weight: 700;
      letter-spacing: 0.04em;
      text-transform: uppercase;
      color: var(--fg);
    }}
    .meta-line {{
      margin-top: 3px;
      font-size: 11.5px;
      color: var(--fg-muted);
      display: flex;
      align-items: center;
      gap: 8px;
      font-family: var(--mono);
    }}
    .meta-sep {{ color: #333333; }}
    .meta-val {{ color: var(--fg-secondary); font-weight: 500; }}

    .actions {{
      display: flex;
      align-items: center;
      gap: 8px;
      flex-wrap: wrap;
    }}
    .btn {{
      height: 34px;
      padding: 0 13px;
      border-radius: 7px;
      border: 1px solid var(--border-strong);
      background: var(--surface);
      color: var(--fg);
      font-family: var(--sans);
      font-size: 12px;
      font-weight: 500;
      cursor: pointer;
      display: inline-flex;
      align-items: center;
      gap: 7px;
      transition: background-color 0.14s ease, border-color 0.14s ease, transform 0.1s ease;
    }}
    .btn:hover:not(:disabled) {{
      background: var(--surface-hover);
      border-color: #444444;
    }}
    .btn:active:not(:disabled) {{
      transform: scale(0.97);
    }}
    .btn:disabled {{
      opacity: 0.55;
      cursor: not-allowed;
    }}
    .btn-white {{
      background: var(--fg);
      color: var(--bg);
      border-color: var(--fg);
      font-weight: 600;
    }}
    .btn-white:hover:not(:disabled) {{
      background: #e4e4e7;
      border-color: #e4e4e7;
    }}

    /* Mismatch Strip */
    .notice {{
      display: none;
      align-items: center;
      justify-content: space-between;
      gap: 16px;
      flex-wrap: wrap;
      background: var(--surface-2);
      border: 1px solid var(--border-strong);
      border-left: 3px solid var(--fg);
      border-radius: 8px;
      padding: 14px 16px;
    }}
    .notice-left {{
      display: flex;
      align-items: flex-start;
      gap: 11px;
    }}
    .notice-title {{
      font-size: 13px;
      font-weight: 600;
      color: var(--fg);
    }}
    .notice-desc {{
      font-size: 12px;
      color: var(--fg-secondary);
      margin-top: 3px;
      line-height: 1.45;
    }}

    /* Primary IP & Fraud Hero */
    .hero-frame {{
      border: 1px solid var(--border);
      background: var(--surface);
      border-radius: 10px;
      overflow: hidden;
    }}
    .hero-top {{
      padding: 22px 24px;
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 24px;
      flex-wrap: wrap;
      border-bottom: 1px solid var(--border);
    }}
    .eyebrow {{
      font-size: 10.5px;
      font-family: var(--mono);
      text-transform: uppercase;
      letter-spacing: 0.09em;
      color: var(--fg-muted);
      display: flex;
      align-items: center;
      gap: 6px;
    }}
    .ip-row {{
      margin-top: 8px;
      display: flex;
      align-items: center;
      gap: 10px;
      flex-wrap: wrap;
    }}
    .ip-value {{
      font-family: var(--mono);
      font-size: 28px;
      font-weight: 700;
      letter-spacing: -0.025em;
      font-variant-numeric: tabular-nums;
      color: var(--fg);
    }}
    .icon-btn {{
      width: 28px;
      height: 28px;
      border-radius: 6px;
      border: 1px solid var(--border-strong);
      background: var(--surface-2);
      color: var(--fg-secondary);
      display: inline-flex;
      align-items: center;
      justify-content: center;
      cursor: pointer;
      transition: all 0.14s ease;
    }}
    .icon-btn:hover {{
      color: var(--fg);
      border-color: #444;
      background: var(--surface-hover);
    }}
    .tag {{
      height: 24px;
      padding: 0 9px;
      border-radius: 5px;
      border: 1px solid var(--border-strong);
      background: var(--surface-2);
      color: var(--fg-secondary);
      font-family: var(--mono);
      font-size: 11px;
      font-weight: 600;
      display: inline-flex;
      align-items: center;
      gap: 6px;
    }}
    .tag-solid {{
      background: var(--fg);
      color: var(--bg);
      border-color: var(--fg);
    }}
    .loc-line {{
      margin-top: 8px;
      font-size: 12px;
      color: var(--fg-secondary);
      display: flex;
      align-items: center;
      gap: 6px;
    }}

    /* Fraud Gauge Block */
    .fraud-block {{
      min-width: 190px;
      padding: 12px 16px;
      background: var(--surface-2);
      border: 1px solid var(--border);
      border-radius: 8px;
    }}
    .fraud-head {{
      display: flex;
      align-items: baseline;
      justify-content: space-between;
      gap: 12px;
    }}
    .fraud-score-num {{
      font-family: var(--mono);
      font-size: 24px;
      font-weight: 700;
      font-variant-numeric: tabular-nums;
      color: var(--fg);
    }}
    .fraud-risk-label {{
      font-family: var(--mono);
      font-size: 10.5px;
      text-transform: uppercase;
      letter-spacing: 0.08em;
      color: var(--fg-secondary);
    }}
    .meter-track {{
      margin-top: 10px;
      height: 4px;
      width: 100%;
      background: #222222;
      border-radius: 2px;
      overflow: hidden;
    }}
    .meter-fill {{
      height: 100%;
      width: 0%;
      background: var(--fg);
      transition: width 0.4s cubic-bezier(0.16, 1, 0.3, 1);
    }}
    .scam-hero-row {{
      margin-top: 10px;
      padding-top: 9px;
      border-top: 1px solid var(--border);
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 10px;
      font-family: var(--mono);
      font-size: 10.5px;
      color: var(--fg-muted);
    }}
    .scam-hero-link {{
      color: var(--fg);
      text-decoration: none;
      font-weight: 600;
      display: inline-flex;
      align-items: center;
      gap: 4px;
    }}
    .scam-hero-link:hover {{ text-decoration: underline; }}

    /* Scamalytics Threat Intel Matrix */
    .scam-summary {{
      padding: 12px 14px;
      border: 1px solid var(--border);
      border-radius: 8px;
      background: var(--bg);
      font-size: 12px;
      line-height: 1.5;
      color: var(--fg-secondary);
    }}
    .scam-grid {{
      display: grid;
      grid-template-columns: repeat(3, minmax(0, 1fr));
      gap: 1px;
      background: var(--border);
      border: 1px solid var(--border);
      border-radius: 8px;
      overflow: hidden;
    }}
    @media (max-width: 720px) {{
      .scam-grid {{ grid-template-columns: repeat(2, minmax(0, 1fr)); }}
    }}
    .scam-cell {{
      background: var(--bg);
      padding: 12px 14px;
      display: flex;
      flex-direction: column;
      gap: 4px;
    }}
    .scam-k {{
      font-family: var(--mono);
      font-size: 10px;
      text-transform: uppercase;
      letter-spacing: 0.07em;
      color: var(--fg-muted);
    }}
    .scam-v {{
      font-family: var(--mono);
      font-size: 12.5px;
      font-weight: 600;
      color: var(--fg);
    }}
    .scam-v.muted {{ color: var(--fg-secondary); font-weight: 500; }}

    /* Hairline 4-Cell Telemetry Grid */
    .telemetry-grid {{
      display: grid;
      grid-template-columns: repeat(4, minmax(0, 1fr));
      gap: 1px;
      background: var(--border);
    }}
    @media (max-width: 820px) {{
      .telemetry-grid {{ grid-template-columns: repeat(2, minmax(0, 1fr)); }}
    }}
    @media (max-width: 480px) {{
      .telemetry-grid {{ grid-template-columns: 1fr; }}
    }}
    .t-cell {{
      background: var(--surface);
      padding: 16px 18px;
      display: flex;
      flex-direction: column;
      gap: 6px;
    }}
    .t-label {{
      font-size: 10.5px;
      font-family: var(--mono);
      text-transform: uppercase;
      letter-spacing: 0.07em;
      color: var(--fg-muted);
      display: flex;
      align-items: center;
      gap: 6px;
    }}
    .t-val {{
      font-size: 13.5px;
      font-weight: 600;
      color: var(--fg);
      word-break: break-word;
    }}
    .t-sub {{
      font-size: 11.5px;
      font-family: var(--mono);
      color: var(--fg-muted);
      word-break: break-word;
    }}

    /* Lower Panels */
    .section {{
      border: 1px solid var(--border);
      background: var(--surface);
      border-radius: 10px;
      padding: 18px 20px;
      display: flex;
      flex-direction: column;
      gap: 14px;
    }}
    .section-head {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      flex-wrap: wrap;
    }}
    .section-title {{
      font-size: 12.5px;
      font-weight: 600;
      color: var(--fg);
      display: flex;
      align-items: center;
      gap: 8px;
    }}
    .section-note {{
      font-size: 11.5px;
      color: var(--fg-muted);
      font-family: var(--mono);
    }}
    .proxy-controls {{
      display: flex;
      align-items: center;
      gap: 8px;
      flex-wrap: wrap;
    }}
    select.select-input {{
      flex: 1;
      min-width: 240px;
      height: 34px;
      padding: 0 12px;
      border-radius: 7px;
      border: 1px solid var(--border-strong);
      background: var(--surface-2);
      color: var(--fg);
      font-size: 12px;
      font-family: var(--mono);
      outline: none;
    }}
    select.select-input:focus {{
      border-color: #666;
    }}

    /* Factors Table */
    .factors {{
      display: flex;
      flex-direction: column;
      border: 1px solid var(--border);
      border-radius: 8px;
      overflow: hidden;
    }}
    .factor-row {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      padding: 10px 14px;
      background: var(--bg);
      border-bottom: 1px solid var(--border);
      font-size: 12px;
      color: var(--fg-secondary);
    }}
    .factor-row:last-child {{ border-bottom: 0; }}
    .factor-left {{
      display: flex;
      align-items: center;
      gap: 9px;
      min-width: 0;
    }}
    .factor-pts {{
      font-family: var(--mono);
      font-size: 11px;
      font-weight: 600;
      padding: 2px 7px;
      border-radius: 4px;
      border: 1px solid var(--border-strong);
      background: var(--surface-2);
      color: var(--fg);
      flex-shrink: 0;
    }}
    .factor-pts.muted {{
      color: var(--fg-muted);
    }}
    .factor-pts.solid {{
      background: var(--fg);
      color: var(--bg);
      border-color: var(--fg);
    }}

    /* Recent IP History List */
    .btn-sm {{
      height: 28px;
      padding: 0 10px;
      font-size: 11.5px;
      border-radius: 6px;
    }}
    .history-tools {{
      display: flex;
      align-items: center;
      gap: 8px;
      flex-wrap: wrap;
    }}
    .seg-control {{
      display: inline-flex;
      border: 1px solid var(--border-strong);
      border-radius: 6px;
      background: var(--bg);
      overflow: hidden;
    }}
    .seg-btn {{
      height: 26px;
      padding: 0 10px;
      border: 0;
      background: transparent;
      color: var(--fg-muted);
      font-family: var(--mono);
      font-size: 11px;
      font-weight: 500;
      cursor: pointer;
      transition: background-color 0.14s ease, color 0.14s ease;
    }}
    .seg-btn + .seg-btn {{
      border-left: 1px solid var(--border-strong);
    }}
    .seg-btn:hover {{
      color: var(--fg);
    }}
    .seg-btn.active {{
      background: var(--surface-2);
      color: var(--fg);
      font-weight: 600;
    }}
    .history-list {{
      display: flex;
      flex-direction: column;
      border: 1px solid var(--border);
      border-radius: 8px;
      overflow-y: auto;
      max-height: 320px;
      background: var(--bg);
    }}
    .history-list::-webkit-scrollbar {{
      width: 6px;
    }}
    .history-list::-webkit-scrollbar-track {{
      background: var(--bg);
    }}
    .history-list::-webkit-scrollbar-thumb {{
      background: #262626;
      border-radius: 3px;
    }}
    .hist-row {{
      display: grid;
      grid-template-columns: minmax(200px, 1.35fr) minmax(130px, 0.9fr) minmax(180px, 1.25fr) auto;
      align-items: center;
      gap: 14px;
      padding: 11px 14px;
      border-bottom: 1px solid var(--border);
      transition: background-color 0.12s ease;
    }}
    .hist-row:last-child {{ border-bottom: 0; }}
    .hist-row:hover {{ background: var(--surface); }}
    .hist-row.is-current {{ background: var(--surface); }}
    @media (max-width: 780px) {{
      .hist-row {{
        grid-template-columns: 1fr auto;
        gap: 8px 12px;
      }}
      .hist-col-meta {{
        grid-column: 1 / -1;
      }}
    }}
    .hist-ip-wrap {{
      display: flex;
      align-items: center;
      gap: 7px;
      flex-wrap: wrap;
      min-width: 0;
    }}
    .hist-ip {{
      font-family: var(--mono);
      font-size: 12.5px;
      font-weight: 600;
      color: var(--fg);
      font-variant-numeric: tabular-nums;
    }}
    .hist-copy {{
      width: 22px;
      height: 22px;
      border-radius: 5px;
      border: 1px solid var(--border);
      background: var(--surface);
      color: var(--fg-muted);
      display: inline-flex;
      align-items: center;
      justify-content: center;
      cursor: pointer;
      transition: all 0.12s ease;
    }}
    .hist-copy svg.lucide {{
      width: 12px;
      height: 12px;
    }}
    .hist-copy:hover {{
      color: var(--fg);
      border-color: var(--border-strong);
      background: var(--surface-2);
    }}
    .hist-badge {{
      font-family: var(--mono);
      font-size: 10px;
      font-weight: 600;
      padding: 1px 6px;
      border-radius: 4px;
      border: 1px solid var(--border-strong);
      background: var(--surface-2);
      color: var(--fg-secondary);
      text-transform: uppercase;
      letter-spacing: 0.04em;
    }}
    .hist-badge.solid {{
      background: var(--fg);
      color: var(--bg);
      border-color: var(--fg);
    }}
    .hist-cell {{
      display: flex;
      flex-direction: column;
      gap: 2px;
      min-width: 0;
    }}
    .hist-main {{
      font-size: 12px;
      font-weight: 500;
      color: var(--fg-secondary);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }}
    .hist-sub {{
      font-family: var(--mono);
      font-size: 11px;
      color: var(--fg-muted);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }}
    .hist-right {{
      display: flex;
      align-items: center;
      gap: 10px;
      justify-content: flex-end;
      flex-shrink: 0;
    }}
    .hist-time {{
      font-family: var(--mono);
      font-size: 11px;
      color: var(--fg-muted);
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }}
    .hist-empty {{
      padding: 20px 14px;
      text-align: center;
      font-size: 12px;
      color: var(--fg-muted);
      font-family: var(--mono);
    }}

    /* Footer Shortcuts */
    .footer-links {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      flex-wrap: wrap;
      gap: 10px;
      padding-top: 4px;
    }}
    .link-group {{
      display: flex;
      align-items: center;
      gap: 6px;
      flex-wrap: wrap;
    }}
    .ext-link {{
      height: 28px;
      padding: 0 10px;
      border-radius: 6px;
      border: 1px solid var(--border);
      background: var(--surface);
      color: var(--fg-secondary);
      text-decoration: none;
      font-size: 11.5px;
      font-family: var(--mono);
      display: inline-flex;
      align-items: center;
      gap: 5px;
      transition: all 0.14s ease;
    }}
    .ext-link:hover {{
      color: var(--fg);
      border-color: var(--border-strong);
      background: var(--surface-2);
    }}
  </style>
</head>
<body>
  <div class="shell">
    <header class="header">
      <div class="identity">
        <div class="mark">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/></svg>
        </div>
        <div class="title-group">
          <h1>Aether Guardian</h1>
          <div class="meta-line">
            <span class="meta-val">{pname_escaped}</span>
            <span class="meta-sep">/</span>
            <span>TARGET_CC: <span class="meta-val">{exp_escaped}</span></span>
            <span class="meta-sep">/</span>
            <span>TZ: <span class="meta-val">{tz_escaped}</span></span>
          </div>
        </div>
      </div>

      <div class="actions">
        <button class="btn" id="btn-recheck" onclick="runCheck()">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/></svg>
          <span>Check IP</span>
        </button>
        <button class="btn btn-white" id="btn-refresh" onclick="refreshProxy()">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>
          <span>Refresh Proxy</span>
        </button>
        <button class="btn" onclick="simulateIpChange()" title="Simulate mid-session IP change">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M14 2v6a2 2 0 0 0 .245.96l5.51 10.08A2 2 0 0 1 18 22H6a2 2 0 0 1-1.755-2.96l5.51-10.08A2 2 0 0 0 10 8V2"/><path d="M6.453 15h11.094"/><path d="M8.5 2h7"/></svg>
          <span>Test Alert</span>
        </button>
      </div>
    </header>

    <div id="mismatch-banner" class="notice">
      <div class="notice-left">
        <svg class="lucide" style="margin-top:2px;" viewBox="0 0 24 24"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/></svg>
        <div>
          <div class="notice-title" id="mismatch-title">Exit Country Mismatch</div>
          <div class="notice-desc" id="mismatch-desc"></div>
        </div>
      </div>
      <button class="btn btn-white" onclick="refreshProxy()">
        <svg class="lucide" viewBox="0 0 24 24"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>
        <span>Refresh Proxy</span>
      </button>
    </div>

    <section class="hero-frame">
      <div class="hero-top">
        <div>
          <div class="eyebrow">
            <svg class="lucide" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/></svg>
            <span>Exit IP Telemetry</span>
          </div>
          <div class="ip-row">
            <span class="ip-value" id="ip-addr">Checking...</span>
            <button class="icon-btn" id="btn-copy-ip" onclick="copyCurrentIp()" title="Copy IP">
              <svg class="lucide" id="copy-icon" viewBox="0 0 24 24"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></svg>
            </button>
            <span class="tag" id="country-pill">--</span>
            <span class="tag" id="proxy-type-pill">SCANNING</span>
          </div>
          <div class="loc-line">
            <svg class="lucide" viewBox="0 0 24 24"><path d="M20 10c0 4.993-5.539 10.193-7.399 11.799a1 1 0 0 1-1.202 0C9.539 20.193 4 14.993 4 10a8 8 0 0 1 16 0"/><circle cx="12" cy="10" r="3"/></svg>
            <span id="location-sub">Fetching network telemetry &amp; Fraud Analytics...</span>
          </div>
        </div>

        <div class="fraud-block">
          <div class="eyebrow">
            <svg class="lucide" viewBox="0 0 24 24"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/></svg>
            <span>Fraud Score</span>
          </div>
          <div class="fraud-head" style="margin-top:6px;">
            <span class="fraud-score-num" id="fraud-score">—</span>
            <span class="fraud-risk-label" id="fraud-risk-label">WAITING</span>
          </div>
          <div class="meter-track">
            <div class="meter-fill" id="fraud-meter"></div>
          </div>
          <div class="scam-hero-row">
            <span>SCAMALYTICS</span>
            <a class="scam-hero-link" id="scam-hero-link" href="https://scamalytics.com/ip" target="_blank" rel="noreferrer">
              <span id="scam-hero-score">Checking...</span>
              <svg class="lucide" style="width:11px;height:11px;" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg>
            </a>
          </div>
        </div>
      </div>

      <div class="telemetry-grid">
        <div class="t-cell">
          <div class="t-label">
            <svg class="lucide" viewBox="0 0 24 24"><path d="M20 10c0 4.993-5.539 10.193-7.399 11.799a1 1 0 0 1-1.202 0C9.539 20.193 4 14.993 4 10a8 8 0 0 1 16 0"/><circle cx="12" cy="10" r="3"/></svg>
            <span>Country &amp; Region</span>
          </div>
          <div class="t-val" id="val-country">—</div>
          <div class="t-sub" id="val-city">—</div>
        </div>
        <div class="t-cell">
          <div class="t-label">
            <svg class="lucide" viewBox="0 0 24 24"><rect x="16" y="16" width="6" height="6" rx="1"/><rect x="2" y="16" width="6" height="6" rx="1"/><rect x="9" y="2" width="6" height="6" rx="1"/><path d="M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3"/><path d="M12 12V8"/></svg>
            <span>Network Classification</span>
          </div>
          <div class="t-val" id="val-proxy-status">—</div>
          <div class="t-sub" id="val-proxy-name">—</div>
        </div>
        <div class="t-cell">
          <div class="t-label">
            <svg class="lucide" viewBox="0 0 24 24"><rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><line x1="6" x2="6.01" y1="6" y2="6"/><line x1="6" x2="6.01" y1="18" y2="18"/></svg>
            <span>ISP / ASN</span>
          </div>
          <div class="t-val" id="val-isp">—</div>
          <div class="t-sub" id="val-asn">—</div>
        </div>
        <div class="t-cell">
          <div class="t-label">
            <svg class="lucide" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/></svg>
            <span>Timezone</span>
          </div>
          <div class="t-val" id="val-tz">—</div>
          <div class="t-sub" id="val-tz-match">—</div>
        </div>
      </div>
    </section>

    <section class="section" id="scamalytics-section">
      <div class="section-head">
        <div class="section-title">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/></svg>
          <span>Scamalytics IP Analytics</span>
          <span class="tag" id="scam-risk-badge">SCANNING</span>
        </div>
        <a class="btn btn-sm" id="scam-open-btn" href="https://scamalytics.com/ip" target="_blank" rel="noreferrer" style="text-decoration:none;">
          <span>scamalytics.com/ip/</span>
          <svg class="lucide" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg>
        </a>
      </div>
      <div class="scam-summary" id="scam-summary">
        Querying Scamalytics threat intelligence for exit IP...
      </div>
      <div class="scam-grid">
        <div class="scam-cell">
          <span class="scam-k">Scamalytics Score</span>
          <span class="scam-v" id="scam-grid-score">—</span>
        </div>
        <div class="scam-cell">
          <span class="scam-k">Anonymizing VPN</span>
          <span class="scam-v muted" id="scam-grid-vpn">—</span>
        </div>
        <div class="scam-cell">
          <span class="scam-k">Residential Proxy</span>
          <span class="scam-v muted" id="scam-grid-res">—</span>
        </div>
        <div class="scam-cell">
          <span class="scam-k">Public / Web Proxy</span>
          <span class="scam-v muted" id="scam-grid-pub">—</span>
        </div>
        <div class="scam-cell">
          <span class="scam-k">Tor Exit Node</span>
          <span class="scam-v muted" id="scam-grid-tor">—</span>
        </div>
        <div class="scam-cell">
          <span class="scam-k">Server / Blacklists</span>
          <span class="scam-v muted" id="scam-grid-bl">—</span>
        </div>
      </div>
    </section>

    <section class="section">
      <div class="section-head">
        <div class="section-title">
          <svg class="lucide" viewBox="0 0 24 24"><line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/></svg>
          <span>Proxy Switcher &amp; Rotation</span>
        </div>
        <span class="section-note">Live hot-swap without restart</span>
      </div>
      <div class="proxy-controls">
        <select id="proxy-select" class="select-input">
          <option value="">Loading saved proxies...</option>
        </select>
        <button class="btn btn-white" onclick="switchSelectedProxy()">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg>
          <span>Switch &amp; Check</span>
        </button>
        <button class="btn" onclick="refreshProxy()">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>
          <span>Rotate IP</span>
        </button>
      </div>
    </section>

    <section class="section">
      <div class="section-head">
        <div class="section-title">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/></svg>
          <span>Fraud Analytics Breakdown</span>
        </div>
        <span class="section-note" id="checked-at">--:--:--</span>
      </div>
      <div class="factors" id="factors-list">
        <div class="factor-row"><span>Awaiting analysis...</span></div>
      </div>
    </section>

    <section class="section" id="history-section">
      <div class="section-head">
        <div class="section-title">
          <svg class="lucide" viewBox="0 0 24 24"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/></svg>
          <span>Recent Exit IPs</span>
          <span class="tag" id="history-count">0</span>
        </div>
        <div class="history-tools">
          <div class="seg-control" role="tablist">
            <button type="button" class="seg-btn active" id="hist-scope-all" onclick="setHistoryScope('all')">All Profiles</button>
            <button type="button" class="seg-btn" id="hist-scope-profile" onclick="setHistoryScope('profile')">This Profile</button>
          </div>
          <button type="button" class="btn btn-sm" id="btn-clear-history" onclick="clearIpHistory()" title="Clear saved IP history">
            <svg class="lucide" viewBox="0 0 24 24"><path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></svg>
            <span>Clear</span>
          </button>
        </div>
      </div>
      <div class="history-list" id="history-list">
        <div class="hist-empty">Loading IP history...</div>
      </div>
    </section>

    <footer class="footer-links">
      <div class="link-group">
        <a class="ext-link" id="footer-scam-link" href="https://scamalytics.com/ip" target="_blank" rel="noreferrer">scamalytics/ip <svg class="lucide" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg></a>
        <a class="ext-link" href="https://whoer.net/" target="_blank" rel="noreferrer">whoer.net <svg class="lucide" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg></a>
        <a class="ext-link" href="https://browserleaks.com/ip" target="_blank" rel="noreferrer">browserleaks/ip <svg class="lucide" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg></a>
        <a class="ext-link" href="https://browserleaks.com/webrtc" target="_blank" rel="noreferrer">webrtc-test <svg class="lucide" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg></a>
        <a class="ext-link" href="https://pixelscan.net/" target="_blank" rel="noreferrer">pixelscan <svg class="lucide" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg></a>
        <a class="ext-link" href="https://abrahamjuliot.github.io/creepjs/" target="_blank" rel="noreferrer">creepjs <svg class="lucide" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg></a>
      </div>
      <span class="section-note">AETHER GUARDIAN v1.0.11</span>
    </footer>
  </div>

  <script>
    const PROFILE_ID = {pid_json};
    let latestIpString = '';
    let historyScope = 'all';
    try {{
      const savedScope = localStorage.getItem('aether_ip_hist_scope');
      if (savedScope === 'profile' || savedScope === 'all') historyScope = savedScope;
    }} catch (_) {{}}
    let historyEntries = [];

    const ICON_REFRESH = '<svg class="lucide" viewBox="0 0 24 24"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>';
    const ICON_REFRESH_SPIN = '<svg class="lucide spin" viewBox="0 0 24 24"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>';
    const ICON_ACTIVITY = '<svg class="lucide" viewBox="0 0 24 24"><path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/></svg>';
    const ICON_CHECK = '<svg class="lucide" viewBox="0 0 24 24"><path d="M20 6 9 17l-5-5"/></svg>';
    const ICON_ALERT = '<svg class="lucide" viewBox="0 0 24 24"><path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/></svg>';
    const ICON_COPY = '<svg class="lucide" viewBox="0 0 24 24"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></svg>';

    function esc(s) {{
      return String(s ?? '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
    }}

    function formatHistTime(isoStr) {{
      if (!isoStr) return '—';
      const d = new Date(isoStr);
      if (isNaN(d.getTime())) return '—';
      const now = new Date();
      const sameDay =
        d.getFullYear() === now.getFullYear() &&
        d.getMonth() === now.getMonth() &&
        d.getDate() === now.getDate();
      if (sameDay) {{
        return d.toLocaleTimeString('en-US', {{ hour: '2-digit', minute: '2-digit', second: '2-digit' }});
      }}
      const day = String(d.getDate()).padStart(2, '0');
      const month = String(d.getMonth() + 1).padStart(2, '0');
      const hm = d.toLocaleTimeString('en-US', {{ hour: '2-digit', minute: '2-digit' }});
      return day + '.' + month + ' ' + hm;
    }}

    function copyCurrentIp() {{
      if (!latestIpString || latestIpString === 'Offline / Timeout') return;
      navigator.clipboard.writeText(latestIpString);
      const btn = document.getElementById('btn-copy-ip');
      btn.innerHTML = ICON_CHECK;
      setTimeout(() => {{ btn.innerHTML = ICON_COPY; }}, 1400);
    }}

    function copyHistoryIp(idx, btn) {{
      const entry = historyEntries[idx];
      if (!entry || !entry.ip) return;
      navigator.clipboard.writeText(entry.ip);
      btn.innerHTML = ICON_CHECK;
      setTimeout(() => {{ btn.innerHTML = ICON_COPY; }}, 1400);
    }}

    function updateScopeButtons() {{
      const allBtn = document.getElementById('hist-scope-all');
      const profBtn = document.getElementById('hist-scope-profile');
      if (allBtn && profBtn) {{
        allBtn.classList.toggle('active', historyScope === 'all');
        profBtn.classList.toggle('active', historyScope === 'profile');
      }}
    }}

    function setHistoryScope(scope) {{
      historyScope = scope === 'profile' ? 'profile' : 'all';
      try {{ localStorage.setItem('aether_ip_hist_scope', historyScope); }} catch (_) {{}}
      updateScopeButtons();
      loadIpHistory();
    }}

    function renderHistoryList() {{
      const container = document.getElementById('history-list');
      const countEl = document.getElementById('history-count');
      if (countEl) countEl.textContent = String(historyEntries.length);

      if (!historyEntries.length) {{
        container.innerHTML = '<div class="hist-empty">No IP history recorded yet.</div>';
        return;
      }}

      container.innerHTML = historyEntries.map((e, idx) => {{
        const isCurrent = latestIpString && e.ip === latestIpString && idx === 0 && e.profileId === PROFILE_ID;
        const isSameIpNow = !isCurrent && latestIpString && e.ip === latestIpString;
        const score = Math.max(0, Math.min(100, Number(e.fraudScore || 0)));
        const scoreCls = score >= 55 ? 'hist-badge solid' : 'hist-badge';
        const netTag = e.isHosting ? 'DC' : e.isProxy ? 'PROXY' : e.isMobile ? 'MOBILE' : e.proxyUsed ? 'RES/ISP' : 'DIRECT';
        const srcTag = e.source === 'auto-change'
          ? '<span class="hist-badge">CHANGED</span>'
          : e.source === 'refresh'
            ? '<span class="hist-badge">ROTATED</span>'
            : '';
        const activeTag = isCurrent
          ? '<span class="hist-badge solid">ACTIVE</span>'
          : isSameIpNow
            ? '<span class="hist-badge">SAME IP</span>'
            : '';
        const repeatTag = Number(e.seenCount || 1) > 1
          ? '<span class="hist-badge">' + esc(e.seenCount) + 'x</span>'
          : '';
        const locMain = (e.countryCode || '--') + ' · ' + (e.countryName || 'Unknown');
        const locSub = e.city || 'Unknown city';
        const metaMain = (e.isp || 'Unknown ISP') + ' (' + netTag + ')';
        const metaParts = [e.proxyTitle || 'Direct'];
        if (historyScope === 'all' && e.profileName) metaParts.push('Profile: ' + e.profileName);
        const fullTime = new Date(e.checkedAt).toLocaleString('en-US');
        const scamHistTag = (typeof e.scamalyticsScore === 'number')
          ? `<span class="hist-badge">SCAM ${{e.scamalyticsScore}}/100</span>`
          : '';

        return `
          <div class="hist-row ${{isCurrent ? 'is-current' : ''}}">
            <div class="hist-ip-wrap">
              <span class="hist-ip">${{esc(e.ip)}}</span>
              <button type="button" class="hist-copy" onclick="copyHistoryIp(${{idx}}, this)" title="Copy IP">${{ICON_COPY}}</button>
              ${{activeTag}}
              ${{srcTag}}
              ${{repeatTag}}
            </div>
            <div class="hist-cell">
              <span class="hist-main">${{esc(locMain)}}</span>
              <span class="hist-sub">${{esc(locSub)}}</span>
            </div>
            <div class="hist-cell hist-col-meta">
              <span class="hist-main">${{esc(metaMain)}}</span>
              <span class="hist-sub">${{esc(metaParts.join(' · '))}}</span>
            </div>
            <div class="hist-right">
              ${{scamHistTag}}
              <span class="${{scoreCls}}">${{score}}/100</span>
              <span class="hist-time" title="${{esc(fullTime)}}">${{esc(formatHistTime(e.checkedAt))}}</span>
            </div>
          </div>
        `;
      }}).join('');
    }}

    async function loadIpHistory() {{
      try {{
        const url = '/api/ip-history?profileId=' + encodeURIComponent(PROFILE_ID)
          + '&scope=' + encodeURIComponent(historyScope)
          + '&limit=30';
        const res = await fetch(url);
        const data = await res.json();
        historyEntries = Array.isArray(data.entries) ? data.entries : [];
        renderHistoryList();
      }} catch (_) {{}}
    }}

    async function clearIpHistory() {{
      try {{
        await fetch('/api/ip-history/clear?profileId=' + encodeURIComponent(PROFILE_ID) + '&scope=' + encodeURIComponent(historyScope), {{
          method: 'POST'
        }});
        await loadIpHistory();
      }} catch (_) {{}}
    }}

    function renderReport(r) {{
      latestIpString = r.ip || '';
      document.getElementById('ip-addr').textContent = r.ip || 'Unknown';

      const cPill = document.getElementById('country-pill');
      cPill.className = r.countryMatchesExpected ? 'tag' : 'tag tag-solid';
      cPill.textContent = r.countryMatchesExpected
        ? r.countryCode + ' / MATCH'
        : r.countryCode + ' != ' + r.expectedCountry;

      const pPill = document.getElementById('proxy-type-pill');
      pPill.className = 'tag';
      if (r.isHosting) {{
        pPill.textContent = 'DATACENTER / VPS';
      }} else if (r.isProxy) {{
        pPill.textContent = 'PROXY / VPN';
      }} else if (r.isMobile) {{
        pPill.textContent = 'MOBILE CARRIER';
      }} else if (r.proxyUsed) {{
        pPill.textContent = 'RESIDENTIAL / ISP';
      }} else {{
        pPill.className = 'tag tag-solid';
        pPill.textContent = 'DIRECT (NO PROXY)';
      }}

      const banner = document.getElementById('mismatch-banner');
      if (!r.countryMatchesExpected && !r.error) {{
        banner.style.display = 'flex';
        document.getElementById('mismatch-title').textContent =
          'Exit country ' + r.countryCode + ' does not match expected (' + r.expectedCountry + ')';
        document.getElementById('mismatch-desc').textContent =
          'Detected ' + r.countryName + '. Click Refresh Proxy or switch to another server below.';
      }} else if (r.error) {{
        banner.style.display = 'flex';
        document.getElementById('mismatch-title').textContent = 'Proxy connection error';
        document.getElementById('mismatch-desc').textContent = r.error;
      }} else {{
        banner.style.display = 'none';
      }}

      document.getElementById('location-sub').textContent = r.error
        ? r.error
        : [r.city, r.region, r.countryName].filter(Boolean).join(', ') + (r.reverseDns ? ' — ' + r.reverseDns : '');

      const score = Math.max(0, Math.min(100, Number(r.fraudScore || 0)));
      document.getElementById('fraud-score').textContent = score + ' / 100';
      document.getElementById('fraud-risk-label').textContent = (r.riskLevel || 'clean').toUpperCase();
      document.getElementById('fraud-meter').style.width = score + '%';

      const scam = r.scamalytics;
      const validIpForLink = (r.ip && r.ip !== 'Offline / Timeout' && r.ip !== 'Unknown') ? r.ip : '';
      const scamUrl = (scam && scam.url) || ('https://scamalytics.com/ip/' + encodeURIComponent(validIpForLink));
      const scamHeroLink = document.getElementById('scam-hero-link');
      const scamOpenBtn = document.getElementById('scam-open-btn');
      const footerScamLink = document.getElementById('footer-scam-link');
      if (scamHeroLink) scamHeroLink.href = scamUrl;
      if (scamOpenBtn) scamOpenBtn.href = scamUrl;
      if (footerScamLink) footerScamLink.href = scamUrl;

      const fmtFlag = (v) => (v === true ? 'YES' : v === false ? 'NO' : 'N/A');
      if (scam && scam.fetchedOk && typeof scam.score === 'number') {{
        document.getElementById('scam-hero-score').textContent = scam.score + ' / 100 · ' + (scam.risk || 'CHECKED');
        const badge = document.getElementById('scam-risk-badge');
        badge.textContent = (scam.risk || 'CHECKED').toUpperCase();
        badge.className = scam.score >= 55 ? 'tag tag-solid' : 'tag';
        document.getElementById('scam-summary').textContent =
          scam.summary || ('Scamalytics IP Fraud Score: ' + scam.score + '/100 (' + scam.risk + ').');
        document.getElementById('scam-grid-score').textContent = scam.score + ' / 100 (' + (scam.risk || '—') + ')';
        document.getElementById('scam-grid-vpn').textContent = fmtFlag(scam.anonymizingVpn);
        document.getElementById('scam-grid-res').textContent = fmtFlag(scam.residentialProxy);
        const pubOrWeb = (scam.publicProxy === true || scam.webProxy === true)
          ? 'YES'
          : (scam.publicProxy === false || scam.webProxy === false) ? 'NO' : 'N/A';
        document.getElementById('scam-grid-pub').textContent = pubOrWeb;
        document.getElementById('scam-grid-tor').textContent = fmtFlag(scam.torExitNode);
        const blList = Array.isArray(scam.blacklists) && scam.blacklists.length > 0
          ? scam.blacklists.join(', ')
          : (scam.isBlacklistedExternal ? 'Listed' : 'Clean');
        const srvLabel = scam.datacenter === true || scam.server === true ? 'Server/DC' : scam.server === false ? 'Residential/ISP' : 'N/A';
        document.getElementById('scam-grid-bl').textContent = srvLabel + ' · ' + blList;
      }} else {{
        const errMsg = (scam && scam.error) || (r.error ? 'Awaiting valid IP' : 'Scamalytics lookup unavailable');
        document.getElementById('scam-hero-score').textContent = 'Unavailable';
        const badge = document.getElementById('scam-risk-badge');
        badge.textContent = 'UNAVAILABLE';
        badge.className = 'tag';
        document.getElementById('scam-summary').textContent = errMsg;
        ['scam-grid-score','scam-grid-vpn','scam-grid-res','scam-grid-pub','scam-grid-tor','scam-grid-bl'].forEach((id) => {{
          const el = document.getElementById(id);
          if (el) el.textContent = '—';
        }});
      }}

      document.getElementById('val-country').textContent = r.countryName + ' (' + r.countryCode + ')';
      document.getElementById('val-city').textContent = [r.city, r.region].filter(Boolean).join(', ') || 'No location data';

      document.getElementById('val-proxy-status').textContent =
        (r.isProxy ? 'Flagged Proxy/VPN' : 'Clean IP Flag') + (r.isHosting ? ' / Hosting' : r.isMobile ? ' / Mobile' : ' / ISP');
      document.getElementById('val-proxy-name').textContent = r.proxyTitle || 'No proxy assigned';

      document.getElementById('val-isp').textContent = r.isp || r.org || '—';
      document.getElementById('val-asn').textContent = r.asn || 'No ASN';

      document.getElementById('val-tz').textContent = r.timezone || '—';
      document.getElementById('val-tz-match').textContent = r.timezoneMatchesProfile
        ? 'Matches profile (' + r.profileTimezone + ')'
        : 'Mismatch (profile: ' + r.profileTimezone + ')';

      document.getElementById('checked-at').textContent = 'CHECKED ' + new Date(r.checkedAt).toLocaleTimeString();

      const list = document.getElementById('factors-list');
      list.innerHTML = (r.factors || []).map((f) => {{
        const icon = f.severity === 'good' ? ICON_CHECK : ICON_ALERT;
        const ptsCls = f.severity === 'high' ? 'factor-pts solid' : f.severity === 'good' ? 'factor-pts muted' : 'factor-pts';
        return `
          <div class="factor-row">
            <div class="factor-left">
              ${{icon}}
              <span>${{esc(f.label)}}</span>
            </div>
            <span class="${{ptsCls}}">${{f.points > 0 ? '+' + f.points : f.points}} pts</span>
          </div>
        `;
      }}).join('');

      if (historyEntries.length) renderHistoryList();
    }}

    async function loadProxiesDropdown() {{
      try {{
        const res = await fetch('/api/proxies?profileId=' + encodeURIComponent(PROFILE_ID));
        const data = await res.json();
        const sel = document.getElementById('proxy-select');
        const list = data.proxies || [];
        if (list.length === 0) {{
          sel.innerHTML = '<option value="">No saved proxies in Aether</option>';
          return;
        }}
        sel.innerHTML = list.map((p) => {{
          const cc = p.countryCode ? ' [' + p.countryCode + ']' : '';
          const ip = p.exitIp ? ' (' + p.exitIp + ')' : '';
          const cur = p.isCurrent ? ' [ACTIVE]' : '';
          return `<option value="${{esc(p.id)}}" ${{p.isCurrent ? 'selected' : ''}}>${{esc(p.title)}} (${{esc(p.protocol.toUpperCase())}})${{esc(cc)}}${{esc(ip)}}${{cur}}</option>`;
        }}).join('');
      }} catch (_) {{}}
    }}

    async function runCheck() {{
      const btn = document.getElementById('btn-recheck');
      btn.disabled = true;
      btn.innerHTML = ICON_REFRESH_SPIN + '<span>Checking...</span>';
      try {{
        const res = await fetch('/api/check?profileId=' + encodeURIComponent(PROFILE_ID));
        const report = await res.json();
        if (!res.ok || !report || typeof report.ip === 'undefined') {{
          throw new Error((report && report.error) || ('HTTP ' + res.status));
        }}
        renderReport(report);
        await loadIpHistory();
      }} catch (err) {{
        document.getElementById('ip-addr').textContent = 'Check failed';
        document.getElementById('location-sub').textContent = String((err && err.message) || err || 'Failed to fetch report');
      }} finally {{
        btn.disabled = false;
        btn.innerHTML = ICON_ACTIVITY + '<span>Check IP</span>';
      }}
    }}

    async function refreshProxy(newProxyId) {{
      const btn = document.getElementById('btn-refresh');
      btn.disabled = true;
      btn.innerHTML = ICON_REFRESH_SPIN + '<span>Refreshing...</span>';
      document.getElementById('ip-addr').textContent = 'Connecting...';
      try {{
        const res = await fetch('/api/refresh-proxy?profileId=' + encodeURIComponent(PROFILE_ID), {{
          method: 'POST',
          headers: {{ 'Content-Type': 'application/json' }},
          body: JSON.stringify(newProxyId ? {{ newProxyId }} : {{}})
        }});
        const report = await res.json();
        if (!res.ok || !report || typeof report.ip === 'undefined') {{
          throw new Error((report && report.error) || ('HTTP ' + res.status));
        }}
        renderReport(report);
        await Promise.all([loadProxiesDropdown(), loadIpHistory()]);
      }} catch (err) {{
        document.getElementById('ip-addr').textContent = 'Proxy error';
        document.getElementById('location-sub').textContent = String((err && err.message) || err || 'Failed to refresh proxy');
      }} finally {{
        btn.disabled = false;
        btn.innerHTML = ICON_REFRESH + '<span>Refresh Proxy</span>';
      }}
    }}

    function switchSelectedProxy() {{
      const val = document.getElementById('proxy-select').value;
      if (!val) return;
      refreshProxy(val);
    }}

    async function simulateIpChange() {{
      await fetch('/api/simulate-ip-change?profileId=' + encodeURIComponent(PROFILE_ID), {{ method: 'POST' }});
    }}

    window.addEventListener('focus', () => {{ loadIpHistory(); }});
    updateScopeButtons();
    loadIpHistory();
    loadProxiesDropdown();
    runCheck();
  </script>
</body>
</html>"##,
        pname_escaped = pname_escaped,
        exp_escaped = exp_escaped,
        tz_escaped = tz_escaped,
        pid_json = pid_json
    )
}

fn render_ip_changed_html(profile_id: &str, guardian_port: u16) -> String {
    let pid_json = serde_json::to_string(profile_id).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Proxy IP Changed — Aether Guardian</title>
  <style>
    :root {{
      --bg: #080808; --surface: #0d0d0d; --surface-2: #141414;
      --border: #1f1f1f; --border-strong: #2e2e2e;
      --fg: #fafafa; --fg-secondary: #a1a1aa; --fg-muted: #71717a;
      --mono: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      --sans: "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    }}
    * {{ box-sizing: border-box; margin: 0; padding: 0; }}
    body {{ background: var(--bg); color: var(--fg); font-family: var(--sans); min-height: 100vh; padding: 36px 24px; -webkit-font-smoothing: antialiased; }}
    svg.lucide {{ width: 14px; height: 14px; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; fill: none; flex-shrink: 0; }}
    .wrap {{ max-width: 880px; margin: 0 auto; display: flex; flex-direction: column; gap: 18px; }}
    .hdr {{ border: 1px solid var(--border-strong); border-left: 3px solid var(--fg); background: var(--surface); border-radius: 10px; padding: 18px 20px; display: flex; align-items: center; justify-content: space-between; gap: 16px; flex-wrap: wrap; }}
    .hdr-l {{ display: flex; align-items: center; gap: 12px; }}
    .hdr h1 {{ font-size: 14px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.04em; }}
    .hdr p {{ font-size: 12px; color: var(--fg-secondary); margin-top: 3px; }}
    .badge {{ font-family: var(--mono); font-size: 11px; font-weight: 600; padding: 4px 10px; border-radius: 5px; border: 1px solid var(--border-strong); background: var(--surface-2); color: var(--fg); }}
    .compare {{ display: grid; grid-template-columns: 1fr auto 1fr; gap: 1px; background: var(--border); border: 1px solid var(--border); border-radius: 10px; overflow: hidden; }}
    @media (max-width: 640px) {{ .compare {{ grid-template-columns: 1fr; }} .arrow-col {{ display: none; }} }}
    .side {{ background: var(--surface); padding: 20px; }}
    .arrow-col {{ background: var(--surface-2); padding: 0 14px; display: flex; align-items: center; justify-content: center; color: var(--fg-secondary); }}
    .k {{ font-size: 10.5px; font-family: var(--mono); text-transform: uppercase; letter-spacing: 0.08em; color: var(--fg-muted); }}
    .ip {{ font-family: var(--mono); font-size: 22px; font-weight: 700; margin: 8px 0; font-variant-numeric: tabular-nums; }}
    .row {{ font-size: 12px; color: var(--fg-secondary); margin-top: 5px; font-family: var(--mono); }}
    .factors {{ border: 1px solid var(--border); background: var(--surface); border-radius: 10px; padding: 18px 20px; display: flex; flex-direction: column; gap: 10px; }}
    .factor-row {{ display: flex; align-items: center; justify-content: space-between; padding: 10px 12px; border-radius: 6px; background: var(--surface-2); border: 1px solid var(--border); font-size: 12px; color: var(--fg-secondary); }}
    .pts {{ font-family: var(--mono); font-size: 11px; font-weight: 600; color: var(--fg); }}
    .actions {{ display: flex; gap: 8px; flex-wrap: wrap; }}
    .btn {{ height: 36px; padding: 0 15px; border-radius: 7px; border: 1px solid var(--border-strong); background: var(--surface-2); color: var(--fg); font-size: 12.5px; font-weight: 500; cursor: pointer; display: inline-flex; align-items: center; gap: 7px; transition: all 0.14s ease; }}
    .btn:hover {{ background: #1e1e1e; }}
    .btn:active {{ transform: scale(0.97); }}
    .btn-white {{ background: var(--fg); color: var(--bg); border-color: var(--fg); font-weight: 600; flex: 1; justify-content: center; }}
    .btn-white:hover {{ background: #e4e4e7; }}
  </style>
</head>
<body>
  <div class="wrap">
    <div class="hdr">
      <div class="hdr-l">
        <svg class="lucide" style="width:18px;height:18px;" viewBox="0 0 24 24"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/></svg>
        <div>
          <h1>Proxy IP Change Detected</h1>
          <p>Verify the new IP telemetry and Fraud Score before continuing your session.</p>
        </div>
      </div>
      <span id="status-badge" class="badge">PENDING_CONFIRM</span>
    </div>

    <div class="compare">
      <div class="side">
        <div class="k">Previous IP</div>
        <div class="ip" id="old-ip">—</div>
        <div class="row" id="old-country">—</div>
        <div class="row" id="old-isp">—</div>
        <div class="row" id="old-score" style="color:var(--fg);">—</div>
      </div>
      <div class="arrow-col">
        <svg class="lucide" style="width:18px;height:18px;" viewBox="0 0 24 24"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg>
      </div>
      <div class="side">
        <div class="k">New IP</div>
        <div class="ip" id="new-ip">—</div>
        <div class="row" id="new-country">—</div>
        <div class="row" id="new-isp">—</div>
        <div class="row" id="new-score" style="color:var(--fg);font-weight:700;">—</div>
        <div class="row" id="new-scam" style="color:var(--fg-secondary);">—</div>
      </div>
    </div>

    <div class="factors">
      <div class="k">Fraud Analytics — New IP Factors</div>
      <div id="factors-body" style="display:flex;flex-direction:column;gap:6px;">Loading...</div>
    </div>

    <div class="actions">
      <button class="btn btn-white" id="btn-confirm" onclick="confirmChange()">
        <svg class="lucide" viewBox="0 0 24 24"><path d="M20 6 9 17l-5-5"/></svg>
        <span>Accept New IP &amp; Continue</span>
      </button>
      <a class="btn" id="btn-open-scam" href="https://scamalytics.com/ip" target="_blank" rel="noreferrer" style="text-decoration:none;">
        <svg class="lucide" viewBox="0 0 24 24"><path d="M7 7h10v10"/><path d="M7 17 17 7"/></svg>
        <span>Open Scamalytics</span>
      </a>
      <button class="btn" onclick="refreshProxy()">
        <svg class="lucide" viewBox="0 0 24 24"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>
        <span>Refresh Proxy</span>
      </button>
      <button class="btn" onclick="window.location.href='http://127.0.0.1:{gport}/start?profileId=' + encodeURIComponent(PROFILE_ID)">
        <svg class="lucide" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/></svg>
        <span>Main Panel</span>
      </button>
    </div>
  </div>

  <script>
    const PROFILE_ID = {pid_json};

    function formatScamLine(rep) {{
      if (!rep || !rep.scamalytics) return 'SCAMALYTICS: Unavailable';
      const s = rep.scamalytics;
      if (typeof s.score !== 'number') return 'SCAMALYTICS: Unavailable';
      return 'SCAMALYTICS: ' + s.score + '/100 (' + (s.risk || 'CHECKED') + ')';
    }}

    async function loadState() {{
      const res = await fetch('/api/ip-state?profileId=' + encodeURIComponent(PROFILE_ID));
      const data = await res.json();
      const pending = data.pendingChange;
      if (!pending) {{
        document.getElementById('status-badge').textContent = 'OK / NO_PENDING';
        if (data.latestIp) {{
          document.getElementById('new-ip').textContent = data.latestIp.ip;
          document.getElementById('new-country').textContent = data.latestIp.countryName + ' (' + data.latestIp.countryCode + ')';
          document.getElementById('new-isp').textContent = data.latestIp.isp + ' / ' + data.latestIp.asn;
          document.getElementById('new-score').textContent = 'FRAUD SCORE: ' + data.latestIp.fraudScore + '/100';
          document.getElementById('new-scam').textContent = formatScamLine(data.latestIp);
          if (data.latestIp.ip) {{
            document.getElementById('btn-open-scam').href = 'https://scamalytics.com/ip/' + encodeURIComponent(data.latestIp.ip);
          }}
        }}
        return;
      }}
      const o = pending.oldReport;
      const n = pending.newReport;
      document.getElementById('status-badge').textContent = pending.confirmed ? 'CONFIRMED' : 'AWAITING_CONFIRM';

      document.getElementById('old-ip').textContent = o.ip;
      document.getElementById('old-country').textContent = o.countryName + ' (' + o.countryCode + ') — ' + (o.city || '');
      document.getElementById('old-isp').textContent = (o.isp || '—') + ' ' + (o.asn || '');
      document.getElementById('old-score').textContent = 'FRAUD SCORE: ' + o.fraudScore + '/100' + (typeof o.scamalyticsScore === 'number' ? ' · SCAM: ' + o.scamalyticsScore : '');

      document.getElementById('new-ip').textContent = n.ip;
      document.getElementById('new-country').textContent = n.countryName + ' (' + n.countryCode + ') — ' + (n.city || '');
      document.getElementById('new-isp').textContent = (n.isp || '—') + ' ' + (n.asn || '');
      document.getElementById('new-score').textContent = 'FRAUD SCORE: ' + n.fraudScore + '/100 (' + (n.riskLevel || '').toUpperCase() + ')';
      document.getElementById('new-scam').textContent = formatScamLine(n);
      if (n.ip) {{
        document.getElementById('btn-open-scam').href = 'https://scamalytics.com/ip/' + encodeURIComponent(n.ip);
      }}

      document.getElementById('factors-body').innerHTML = (n.factors || []).map((f) => `
        <div class="factor-row">
          <span>${{f.label}}</span>
          <span class="pts">${{f.points > 0 ? '+' + f.points : f.points}} pts</span>
        </div>
      `).join('');
    }}

    async function confirmChange() {{
      await fetch('/api/confirm-ip-change?profileId=' + encodeURIComponent(PROFILE_ID), {{ method: 'POST' }});
      await loadState();
      document.getElementById('btn-confirm').innerHTML = '<svg class="lucide" viewBox="0 0 24 24"><path d="M20 6 9 17l-5-5"/></svg><span>Confirmed — tabs unlocked</span>';
    }}

    async function refreshProxy() {{
      await fetch('/api/refresh-proxy?profileId=' + encodeURIComponent(PROFILE_ID), {{
        method: 'POST',
        headers: {{ 'Content-Type': 'application/json' }},
        body: JSON.stringify({{}})
      }});
      window.location.href = '/start?profileId=' + encodeURIComponent(PROFILE_ID);
    }}

    loadState();
  </script>
</body>
</html>"##,
        gport = guardian_port,
        pid_json = pid_json
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
