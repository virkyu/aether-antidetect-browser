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
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{oneshot, Mutex, RwLock};
use tower_http::cors::CorsLayer;
use uuid::Uuid;

use crate::browser::cdp::CdpCommandSender;
use crate::browser::proxy_bridge::{UpstreamProxyConfig, UpstreamProxyType};
use crate::models::{FingerprintConfig, Proxy, ProxyProtocol, ProxyStatus};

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
    pub epoch: Option<Arc<AtomicU64>>,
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
        epoch: Option<Arc<AtomicU64>>,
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
        let (fp, proxy_meta, cdp_sender) = {
            let map = self.sessions.lock().await;
            let Some(sess) = map.get(profile_id) else {
                return;
            };
            (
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
                sess.latest_ip = Some(new_report);
                sess.pending_change = Some(alert);
            }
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

fn build_reqwest_client_for_upstream(
    upstream: Option<&UpstreamProxyConfig>,
    timeout_secs: u64,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent("Aether-Guardian/1.0.6");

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
    connection: Option<IpWhoConn>,
    timezone: Option<IpWhoTz>,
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
            label: "Brak podpiętego proxy (Połączenie bezpośrednie / Real IP)".to_string(),
            points: 22,
            severity: "warn".to_string(),
        });
    } else {
        factors.push(FraudFactor {
            label: "Ruch izolowany przez tunel proxy + lokalny Proxy Bridge".to_string(),
            points: 0,
            severity: "good".to_string(),
        });
    }

    if is_proxy {
        score += 32;
        factors.push(FraudFactor {
            label: "Wykryto sygnaturę Proxy / VPN w bazie threat-intel".to_string(),
            points: 32,
            severity: "high".to_string(),
        });
    }

    if is_hosting {
        score += 26;
        factors.push(FraudFactor {
            label: "ASN typu Hosting / Datacenter / VPS (wyższe ryzyko banów kont)".to_string(),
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
            label: "Wykryto infrastrukturę chmurową / serwerownię po nazwie ISP/ASN".to_string(),
            points: 20,
            severity: "warn".to_string(),
        });
    }

    if is_mobile {
        score -= 5;
        factors.push(FraudFactor {
            label: "Sieć komórkowa (Mobile Carrier IP — wysoka reputacja zaufania)".to_string(),
            points: -5,
            severity: "good".to_string(),
        });
    }

    let exp = expected_country.trim().to_uppercase();
    let country_matches = exp == "ALL" || exp.is_empty() || country_code.eq_ignore_ascii_case(&exp);
    if !country_matches {
        score += 18;
        factors.push(FraudFactor {
            label: format!("Niezgodny kraj wyjścia: wykryto {} zamiast oczekiwanego {}", country_code, exp),
            points: 18,
            severity: "warn".to_string(),
        });
    } else if exp != "ALL" && !exp.is_empty() {
        factors.push(FraudFactor {
            label: format!("Kraj wyjścia {} zgodny z oczekiwanym ({})", country_code, exp),
            points: 0,
            severity: "good".to_string(),
        });
    }

    let tz_matches = ip_timezone.is_empty() || ip_timezone.eq_ignore_ascii_case(profile_timezone);
    if !tz_matches {
        score += 14;
        factors.push(FraudFactor {
            label: format!(
                "Niezgodność strefy czasowej: profil ma '{}', a IP '{}'",
                profile_timezone, ip_timezone
            ),
            points: 14,
            severity: "warn".to_string(),
        });
    } else if !ip_timezone.is_empty() {
        factors.push(FraudFactor {
            label: format!("Strefa czasowa profilu ({}) spójna z lokalizacją IP", ip_timezone),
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

async fn inspect_ip_and_fraud(
    upstream: Option<&UpstreamProxyConfig>,
    proxy_meta: Option<&GuardianProxyMeta>,
    fp: &FingerprintConfig,
    settings: &GuardianSettings,
) -> IpCheckReport {
    let proxy_used = upstream.is_some();
    let proxy_title = proxy_meta
        .map(|m| m.title.clone())
        .unwrap_or_else(|| "Direct Connection (Brak Proxy)".to_string());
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
                let cc = data.country_code.unwrap_or_else(|| "??".to_string());
                let tz = data.timezone.unwrap_or_default();
                let isp = data.isp.unwrap_or_default();
                let org = data.org.unwrap_or_default();
                let asn = data.as_field.unwrap_or_default();
                let is_proxy = data.proxy.unwrap_or(false);
                let is_hosting = data.hosting.unwrap_or(false);
                let is_mobile = data.mobile.unwrap_or(false);

                let (score, risk_level, country_ok, tz_ok, factors) = compute_fraud_analytics(
                    &cc,
                    &tz,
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

                return IpCheckReport {
                    ip: data.query.unwrap_or_else(|| "Unknown".to_string()),
                    country_code: cc,
                    country_name: data.country.unwrap_or_else(|| "Unknown".to_string()),
                    region: data.region_name.unwrap_or_default(),
                    city: data.city.unwrap_or_default(),
                    timezone: tz,
                    isp,
                    org,
                    asn,
                    reverse_dns: data.reverse.unwrap_or_default(),
                    is_proxy,
                    is_hosting,
                    is_mobile,
                    fraud_score: score,
                    risk_level,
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
            }
        }
    }

    // Secondary fallback: ipwho.is
    if let Ok(resp) = client.get("https://ipwho.is/").send().await {
        if let Ok(data) = resp.json::<IpWhoIsResp>().await {
            if data.success.unwrap_or(false) {
                let cc = data.country_code.unwrap_or_else(|| "??".to_string());
                let tz = data.timezone.and_then(|t| t.id).unwrap_or_default();
                let conn = data.connection;
                let isp = conn.as_ref().and_then(|c| c.isp.clone()).unwrap_or_default();
                let org = conn.as_ref().and_then(|c| c.org.clone()).unwrap_or_default();
                let asn = conn
                    .as_ref()
                    .and_then(|c| c.asn)
                    .map(|a| format!("AS{}", a))
                    .unwrap_or_default();

                let (score, risk_level, country_ok, tz_ok, factors) = compute_fraud_analytics(
                    &cc,
                    &tz,
                    &isp,
                    &org,
                    &asn,
                    false,
                    false,
                    false,
                    proxy_used,
                    &settings.expected_country,
                    &fp.timezone,
                );

                return IpCheckReport {
                    ip: data.ip.unwrap_or_else(|| "Unknown".to_string()),
                    country_code: cc,
                    country_name: data.country.unwrap_or_else(|| "Unknown".to_string()),
                    region: data.region.unwrap_or_default(),
                    city: data.city.unwrap_or_default(),
                    timezone: tz,
                    isp,
                    org,
                    asn,
                    reverse_dns: String::new(),
                    is_proxy: false,
                    is_hosting: false,
                    is_mobile: false,
                    fraud_score: score,
                    risk_level,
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
            }
        }
    }

    error_report(
        "Nie udało się połączyć z API sprawdzania IP przez wybrane proxy (Sprawdź czy proxy żyje lub użyj Odśwież Proxy)".to_string(),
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
        country_name: "Brak połączenia".to_string(),
        region: String::new(),
        city: String::new(),
        timezone: String::new(),
        isp: "Błąd połączenia proxy".to_string(),
        org: String::new(),
        asn: String::new(),
        reverse_dns: String::new(),
        is_proxy: false,
        is_hosting: false,
        is_mobile: false,
        fraud_score: 100,
        risk_level: "high".to_string(),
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
    let (upstream_opt, proxy_meta, fp) = {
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
        (upstream, sess.proxy_meta.clone(), sess.fp.clone())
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

    (StatusCode::OK, Json(serde_json::to_value(report).unwrap())).into_response()
}

async fn handle_api_refresh_proxy(
    State(svc): State<Arc<GuardianService>>,
    Query(q): Query<ProfileQuery>,
    body: Option<Json<RefreshProxyBody>>,
) -> impl IntoResponse {
    let req_body = body.map(|b| b.0).unwrap_or_default();

    // Mark refreshing so background monitor doesn't raise a false alert mid-rotation
    let (shared_cfg_opt, epoch_opt, mut proxy_meta, fp) = {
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
        ep.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    let upstream_opt = match &shared_cfg_opt {
        Some(arc_cfg) => arc_cfg.read().await.clone(),
        None => None,
    };
    let settings = svc.settings.read().await.clone();
    let report = inspect_ip_and_fraud(upstream_opt.as_ref(), proxy_meta.as_ref(), &fp, &settings).await;

    {
        let mut map = svc.sessions.lock().await;
        if let Some(sess) = map.get_mut(&q.profile_id) {
            sess.proxy_meta = proxy_meta;
            sess.latest_ip = Some(report.clone());
            if report.error.is_none() {
                sess.baseline_ip = Some(report.clone());
            }
            sess.pending_change = None;
            sess.is_refreshing = false;
        }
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

        let (score, risk_level, country_ok, tz_ok, factors) = compute_fraud_analytics(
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
            fraud_score: score,
            risk_level,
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
<html lang="pl">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Aether Guardian — {pname_escaped}</title>
  <style>
    :root {{
      --bg: #09090b; --card: #111114; --card-2: #17171c; --border: #23232a;
      --text: #fafafa; --muted: #a1a1aa; --green: #10b981; --amber: #f59e0b; --red: #ef4444; --blue: #3b82f6;
    }}
    * {{ box-sizing: border-box; margin: 0; padding: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }}
    body {{ background: radial-gradient(circle at top center, #14141d 0%, var(--bg) 55%); color: var(--text); min-height: 100vh; padding: 28px 20px; }}
    .wrap {{ max-width: 980px; margin: 0 auto; display: flex; flex-direction: column; gap: 18px; animation: fadeUp 0.35s ease; }}
    @keyframes fadeUp {{ from {{ opacity: 0; transform: translateY(10px); }} to {{ opacity: 1; transform: translateY(0); }} }}
    @keyframes spin {{ to {{ transform: rotate(360deg); }} }}
    .topbar {{ display: flex; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap; }}
    .brand {{ display: flex; align-items: center; gap: 12px; }}
    .logo-badge {{ width: 40px; height: 40px; border-radius: 12px; background: linear-gradient(135deg, #27272a, #111); border: 1px solid #3f3f46; display: flex; align-items: center; justify-content: center; font-weight: 900; font-size: 18px; letter-spacing: -0.05em; }}
    .brand h1 {{ font-size: 16px; font-weight: 800; letter-spacing: 0.04em; text-transform: uppercase; }}
    .brand p {{ font-size: 12px; color: var(--muted); margin-top: 2px; }}
    .btn-row {{ display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }}
    button, select {{ font-family: inherit; }}
    .btn {{ border: 1px solid var(--border); background: var(--card-2); color: var(--text); padding: 9px 14px; border-radius: 10px; font-size: 12.5px; font-weight: 600; cursor: pointer; display: inline-flex; align-items: center; gap: 7px; transition: all 0.15s ease; }}
    .btn:hover {{ border-color: #3f3f46; background: #1e1e25; transform: translateY(-1px); }}
    .btn:active {{ transform: scale(0.96); }}
    .btn-primary {{ background: #fafafa; color: #09090b; border-color: #fafafa; }}
    .btn-primary:hover {{ background: #e4e4e7; }}
    .btn-warn {{ background: rgba(245,158,11,0.16); color: #fbbf24; border-color: rgba(245,158,11,0.45); }}
    .btn-warn:hover {{ background: rgba(245,158,11,0.24); }}
    .hero {{ background: var(--card); border: 1px solid var(--border); border-radius: 16px; padding: 20px 22px; display: flex; align-items: center; justify-content: space-between; gap: 18px; flex-wrap: wrap; transition: border-color 0.25s ease, box-shadow 0.25s ease; }}
    .hero.clean {{ border-color: rgba(16,185,129,0.45); box-shadow: 0 0 32px rgba(16,185,129,0.09); }}
    .hero.warn {{ border-color: rgba(245,158,11,0.55); box-shadow: 0 0 32px rgba(245,158,11,0.14); }}
    .hero.high {{ border-color: rgba(239,68,68,0.55); box-shadow: 0 0 32px rgba(239,68,68,0.14); }}
    .ip-main {{ font-family: ui-monospace, monospace; font-size: 28px; font-weight: 800; letter-spacing: -0.02em; display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }}
    .pill {{ font-size: 11px; font-weight: 700; padding: 4px 10px; border-radius: 999px; border: 1px solid var(--border); background: var(--card-2); display: inline-flex; align-items: center; gap: 6px; }}
    .pill.clean {{ color: #34d399; border-color: rgba(16,185,129,0.4); background: rgba(16,185,129,0.12); }}
    .pill.warn {{ color: #fbbf24; border-color: rgba(245,158,11,0.4); background: rgba(245,158,11,0.12); }}
    .pill.high {{ color: #f87171; border-color: rgba(239,68,68,0.4); background: rgba(239,68,68,0.12); }}
    .gauge-box {{ display: flex; align-items: center; gap: 14px; }}
    .gauge-num {{ font-size: 26px; font-weight: 900; font-family: ui-monospace, monospace; text-align: center; }}
    .gauge-sub {{ font-size: 10px; text-transform: uppercase; letter-spacing: 0.08em; color: var(--muted); text-align: center; }}
    .alert-banner {{ background: rgba(245,158,11,0.12); border: 1px solid rgba(245,158,11,0.45); border-radius: 14px; padding: 14px 18px; display: none; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap; }}
    .grid {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 12px; }}
    .card {{ background: var(--card); border: 1px solid var(--border); border-radius: 14px; padding: 15px 16px; }}
    .card-k {{ font-size: 11px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); font-weight: 700; }}
    .card-v {{ font-size: 14px; font-weight: 700; margin-top: 6px; word-break: break-word; }}
    .card-sub {{ font-size: 11.5px; color: var(--muted); margin-top: 4px; font-family: ui-monospace, monospace; }}
    .panel {{ background: var(--card); border: 1px solid var(--border); border-radius: 14px; padding: 16px 18px; display: flex; flex-direction: column; gap: 12px; }}
    .panel-title {{ font-size: 13px; font-weight: 700; display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }}
    .factor-list {{ display: flex; flex-direction: column; gap: 7px; }}
    .factor {{ display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 9px 12px; border-radius: 10px; background: var(--card-2); border: 1px solid var(--border); font-size: 12px; }}
    .pts {{ font-family: ui-monospace, monospace; font-weight: 800; font-size: 11.5px; padding: 2px 7px; border-radius: 6px; }}
    .pts.good {{ color: #34d399; background: rgba(16,185,129,0.12); }}
    .pts.warn {{ color: #fbbf24; background: rgba(245,158,11,0.12); }}
    .pts.high {{ color: #f87171; background: rgba(239,68,68,0.14); }}
    .switcher {{ display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }}
    select {{ background: var(--card-2); color: var(--text); border: 1px solid var(--border); padding: 9px 12px; border-radius: 10px; font-size: 12.5px; min-width: 240px; flex: 1; }}
    .links {{ display: flex; gap: 8px; flex-wrap: wrap; }}
    .links a {{ text-decoration: none; color: var(--muted); font-size: 12px; padding: 7px 12px; border-radius: 9px; background: var(--card); border: 1px solid var(--border); transition: all 0.15s ease; }}
    .links a:hover {{ color: var(--text); border-color: #3f3f46; }}
    .spinner {{ width: 14px; height: 14px; border: 2px solid currentColor; border-top-color: transparent; border-radius: 50%; display: inline-block; animation: spin 0.7s linear infinite; }}
  </style>
</head>
<body>
  <div class="wrap">
    <div class="topbar">
      <div class="brand">
        <div class="logo-badge">Æ</div>
        <div>
          <h1>Aether Guardian • {pname_escaped}</h1>
          <p>Oczekiwany kraj: <strong>{exp_escaped}</strong> • Strefa profilu: <span style="font-family:monospace">{tz_escaped}</span></p>
        </div>
      </div>
      <div class="btn-row">
        <button class="btn" id="btn-recheck" onclick="runCheck()">🔍 Sprawdź ponownie</button>
        <button class="btn btn-warn" id="btn-refresh" onclick="refreshProxy()">🔄 Odśwież Proxy</button>
        <button class="btn" onclick="simulateIpChange()" title="Przetestuj alert zmiany IP i nową kartę">🧪 Testuj zmianę IP</button>
      </div>
    </div>

    <div id="mismatch-banner" class="alert-banner">
      <div>
        <strong style="color:#fbbf24;font-size:13.5px;" id="mismatch-title">⚠️ Uwaga: Adres IP nie należy do oczekiwanego kraju!</strong>
        <p style="font-size:12px;color:#e4e4e7;margin-top:3px;" id="mismatch-desc"></p>
      </div>
      <button class="btn btn-warn" onclick="refreshProxy()">🔄 Odśwież Proxy / Zmień na inne IP</button>
    </div>

    <div id="hero" class="hero">
      <div>
        <div style="font-size:11px;text-transform:uppercase;letter-spacing:0.08em;color:var(--muted);font-weight:700;">Aktualny adres wyjściowy IP</div>
        <div class="ip-main">
          <span id="ip-addr"><span class="spinner"></span> Sprawdzanie...</span>
          <span id="country-pill" class="pill">Ładowanie...</span>
          <span id="proxy-type-pill" class="pill">Sieć</span>
        </div>
        <div id="location-sub" style="font-size:12.5px;color:var(--muted);margin-top:6px;">Trwa analiza trasy proxy i bazy Fraud Analytics...</div>
      </div>

      <div class="gauge-box">
        <div style="padding:10px 16px;border-radius:12px;background:var(--card-2);border:1px solid var(--border);min-width:118px;">
          <div class="gauge-num" id="fraud-score">—</div>
          <div class="gauge-sub">Fraud Score / 100</div>
        </div>
      </div>
    </div>

    <div class="grid">
      <div class="card">
        <div class="card-k">Kraj i Lokalizacja</div>
        <div class="card-v" id="val-country">—</div>
        <div class="card-sub" id="val-city">—</div>
      </div>
      <div class="card">
        <div class="card-k">Status Proxy / Sieć</div>
        <div class="card-v" id="val-proxy-status">—</div>
        <div class="card-sub" id="val-proxy-name">—</div>
      </div>
      <div class="card">
        <div class="card-k">Dostawca / ISP & ASN</div>
        <div class="card-v" id="val-isp">—</div>
        <div class="card-sub" id="val-asn">—</div>
      </div>
      <div class="card">
        <div class="card-k">Strefa czasowa IP vs Profil</div>
        <div class="card-v" id="val-tz">—</div>
        <div class="card-sub" id="val-tz-match">—</div>
      </div>
    </div>

    <div class="panel">
      <div class="panel-title">
        <span>🛡️ Przełącznik & Rotacja Proxy bezpośrednio z przeglądarki</span>
        <span style="font-size:11px;color:var(--muted);font-weight:500;">Zmienia wyjście bez restartowania przeglądarki</span>
      </div>
      <div class="switcher">
        <select id="proxy-select">
          <option value="">Ładowanie listy proxy z Aether...</option>
        </select>
        <button class="btn btn-primary" onclick="switchSelectedProxy()">⚡ Przełącz na wybrane proxy & sprawdź</button>
        <button class="btn btn-warn" onclick="refreshProxy()">🔄 Odśwież obecne proxy</button>
      </div>
    </div>

    <div class="panel">
      <div class="panel-title">
        <span>📊 Analiza Fraud Analytics (Składowe ryzyka)</span>
        <span id="checked-at" style="font-size:11px;color:var(--muted);font-family:monospace;"></span>
      </div>
      <div class="factor-list" id="factors-list">
        <div class="factor"><span>Czekam na wyniki analizy...</span></div>
      </div>
    </div>

    <div class="links">
      <a href="https://whoer.net/" target="_blank" rel="noreferrer">Whoer.net</a>
      <a href="https://browserleaks.com/ip" target="_blank" rel="noreferrer">BrowserLeaks IP/DNS</a>
      <a href="https://browserleaks.com/webrtc" target="_blank" rel="noreferrer">WebRTC Test</a>
      <a href="https://pixelscan.net/" target="_blank" rel="noreferrer">Pixelscan</a>
      <a href="https://abrahamjuliot.github.io/creepjs/" target="_blank" rel="noreferrer">CreepJS</a>
      <a href="https://www.google.com/" target="_blank" rel="noreferrer">Google</a>
    </div>
  </div>

  <script>
    const PROFILE_ID = {pid_json};

    function flagEmoji(cc) {{
      if (!cc || cc.length !== 2 || cc === '??') return '🌐';
      return cc.toUpperCase().replace(/./g, (c) => String.fromCodePoint(127397 + c.charCodeAt(0)));
    }}

    function esc(s) {{
      return String(s ?? '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
    }}

    function renderReport(r) {{
      const hero = document.getElementById('hero');
      hero.className = 'hero ' + (r.riskLevel || 'clean');

      document.getElementById('ip-addr').textContent = r.ip || 'Unknown';
      const cPill = document.getElementById('country-pill');
      cPill.className = 'pill ' + (r.countryMatchesExpected ? 'clean' : 'warn');
      cPill.textContent = flagEmoji(r.countryCode) + ' ' + r.countryCode + (r.countryMatchesExpected ? ' (Zgodny)' : ' (Inny niż ' + r.expectedCountry + ')');

      const pPill = document.getElementById('proxy-type-pill');
      if (r.isHosting) {{
        pPill.className = 'pill high';
        pPill.textContent = 'Datacenter / Hosting';
      }} else if (r.isProxy) {{
        pPill.className = 'pill warn';
        pPill.textContent = 'Proxy / VPN Flag';
      }} else if (r.isMobile) {{
        pPill.className = 'pill clean';
        pPill.textContent = 'Mobile Carrier';
      }} else if (r.proxyUsed) {{
        pPill.className = 'pill clean';
        pPill.textContent = 'Residential / Clean';
      }} else {{
        pPill.className = 'pill warn';
        pPill.textContent = 'Bezpośrednie (Brak proxy)';
      }}

      const banner = document.getElementById('mismatch-banner');
      if (!r.countryMatchesExpected && !r.error) {{
        banner.style.display = 'flex';
        document.getElementById('mismatch-title').textContent =
          '⚠️ Wykryto kraj ' + flagEmoji(r.countryCode) + ' ' + r.countryName + ' (' + r.countryCode + ') zamiast oczekiwanego ' + r.expectedCountry + '!';
        document.getElementById('mismatch-desc').textContent =
          'Możesz jednym kliknięciem odświeżyć obecne proxy (rotacja IP) lub przełączyć się na inne proxy poniżej i sprawdzić ponownie.';
      }} else if (r.error) {{
        banner.style.display = 'flex';
        document.getElementById('mismatch-title').textContent = '🔴 Błąd połączenia przez proxy';
        document.getElementById('mismatch-desc').textContent = r.error;
      }} else {{
        banner.style.display = 'none';
      }}

      document.getElementById('location-sub').textContent = r.error
        ? r.error
        : [r.city, r.region, r.countryName].filter(Boolean).join(', ') + (r.reverseDns ? ' • rDNS: ' + r.reverseDns : '');

      const fScore = document.getElementById('fraud-score');
      fScore.textContent = r.fraudScore + '';
      fScore.style.color = r.fraudScore >= 60 ? '#f87171' : r.fraudScore >= 30 ? '#fbbf24' : '#34d399';

      document.getElementById('val-country').textContent = flagEmoji(r.countryCode) + ' ' + r.countryName + ' (' + r.countryCode + ')';
      document.getElementById('val-city').textContent = [r.city, r.region].filter(Boolean).join(', ') || 'Brak danych miasta';

      document.getElementById('val-proxy-status').textContent =
        (r.isProxy ? 'Wykryto Proxy/VPN' : 'Nie wykryto flagi Proxy') + (r.isHosting ? ' • Datacenter' : r.isMobile ? ' • Mobile' : ' • Residential/ISP');
      document.getElementById('val-proxy-name').textContent = r.proxyTitle || 'Brak';

      document.getElementById('val-isp').textContent = r.isp || r.org || '—';
      document.getElementById('val-asn').textContent = r.asn || 'Brak ASN';

      document.getElementById('val-tz').textContent = r.timezone || '—';
      document.getElementById('val-tz-match').textContent = r.timezoneMatchesProfile
        ? '✅ Zgodna z profilem (' + r.profileTimezone + ')'
        : '⚠️ Profil: ' + r.profileTimezone + ' (różna!)';

      document.getElementById('checked-at').textContent = 'Sprawdzono: ' + new Date(r.checkedAt).toLocaleTimeString();

      const list = document.getElementById('factors-list');
      list.innerHTML = (r.factors || []).map((f) => `
        <div class="factor">
          <span>${{esc(f.label)}}</span>
          <span class="pts ${{esc(f.severity)}}">${{f.points > 0 ? '+' + f.points : f.points}} pkt</span>
        </div>
      `).join('');
    }}

    async function loadProxiesDropdown() {{
      try {{
        const res = await fetch('/api/proxies?profileId=' + encodeURIComponent(PROFILE_ID));
        const data = await res.json();
        const sel = document.getElementById('proxy-select');
        const list = data.proxies || [];
        if (list.length === 0) {{
          sel.innerHTML = '<option value="">Brak zapisanych proxy w bazie Aether</option>';
          return;
        }}
        sel.innerHTML = list.map((p) => {{
          const cc = p.countryCode ? ' [' + p.countryCode + ']' : '';
          const ip = p.exitIp ? ' (' + p.exitIp + ')' : '';
          const cur = p.isCurrent ? ' ⭐ AKTYWNE' : '';
          return `<option value="${{esc(p.id)}}" ${{p.isCurrent ? 'selected' : ''}}>${{esc(p.title)}} (${{esc(p.protocol.toUpperCase())}})${{esc(cc)}}${{esc(ip)}}${{cur}}</option>`;
        }}).join('');
      }} catch (_) {{}}
    }}

    async function runCheck() {{
      const btn = document.getElementById('btn-recheck');
      btn.disabled = true;
      btn.innerHTML = '<span class="spinner"></span> Sprawdzanie...';
      try {{
        const res = await fetch('/api/check?profileId=' + encodeURIComponent(PROFILE_ID));
        const report = await res.json();
        renderReport(report);
      }} finally {{
        btn.disabled = false;
        btn.innerHTML = '🔍 Sprawdź ponownie';
      }}
    }}

    async function refreshProxy(newProxyId) {{
      const btn = document.getElementById('btn-refresh');
      btn.disabled = true;
      btn.innerHTML = '<span class="spinner"></span> Odświeżanie IP...';
      document.getElementById('ip-addr').innerHTML = '<span class="spinner"></span> Odświeżanie proxy...';
      try {{
        const res = await fetch('/api/refresh-proxy?profileId=' + encodeURIComponent(PROFILE_ID), {{
          method: 'POST',
          headers: {{ 'Content-Type': 'application/json' }},
          body: JSON.stringify(newProxyId ? {{ newProxyId }} : {{}})
        }});
        const report = await res.json();
        renderReport(report);
        await loadProxiesDropdown();
      }} finally {{
        btn.disabled = false;
        btn.innerHTML = '🔄 Odśwież Proxy';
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
<html lang="pl">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>⚠️ Zmiana IP Proxy — Aether Guardian</title>
  <style>
    :root {{ --bg: #09090b; --card: #111114; --card-2: #18181d; --border: #27272f; --text: #fafafa; --muted: #a1a1aa; }}
    * {{ box-sizing: border-box; margin: 0; padding: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }}
    body {{ background: #09090b; color: var(--text); min-height: 100vh; padding: 32px 20px; }}
    .wrap {{ max-width: 880px; margin: 0 auto; display: flex; flex-direction: column; gap: 18px; }}
    .alert-hdr {{ background: rgba(245,158,11,0.12); border: 1px solid rgba(245,158,11,0.5); border-radius: 16px; padding: 20px 22px; display: flex; align-items: center; justify-content: space-between; gap: 16px; flex-wrap: wrap; }}
    .compare {{ display: grid; grid-template-columns: 1fr auto 1fr; gap: 14px; align-items: stretch; }}
    .side {{ background: var(--card); border: 1px solid var(--border); border-radius: 14px; padding: 18px; }}
    .side.new {{ border-color: rgba(245,158,11,0.45); }}
    .k {{ font-size: 11px; text-transform: uppercase; letter-spacing: 0.08em; color: var(--muted); font-weight: 700; }}
    .ip {{ font-family: ui-monospace, monospace; font-size: 22px; font-weight: 800; margin: 6px 0; }}
    .row {{ font-size: 12.5px; color: #d4d4d8; margin-top: 6px; }}
    .factors {{ background: var(--card); border: 1px solid var(--border); border-radius: 14px; padding: 18px; display: flex; flex-direction: column; gap: 8px; }}
    .factor {{ display: flex; justify-content: space-between; padding: 9px 12px; border-radius: 10px; background: var(--card-2); border: 1px solid var(--border); font-size: 12px; }}
    .actions {{ display: flex; gap: 10px; flex-wrap: wrap; }}
    button {{ border: 0; border-radius: 10px; padding: 12px 18px; font-size: 13px; font-weight: 700; cursor: pointer; transition: transform 0.12s ease; }}
    button:active {{ transform: scale(0.96); }}
    .btn-ok {{ background: #10b981; color: #042f2e; flex: 1; }}
    .btn-ref {{ background: rgba(59,130,246,0.18); color: #93c5fd; border: 1px solid rgba(59,130,246,0.45); }}
    .btn-start {{ background: #27272a; color: #fafafa; border: 1px solid #3f3f46; }}
  </style>
</head>
<body>
  <div class="wrap">
    <div class="alert-hdr">
      <div>
        <h1 style="font-size:18px;font-weight:800;color:#fbbf24;">⚠️ Wykryto zmianę adresu IP podczas korzystania z Proxy!</h1>
        <p style="font-size:12.5px;color:#e4e4e7;margin-top:4px;">Sprawdź nowe parametry IP i Fraud Analytics przed przejściem dalej na pozostałych kartach.</p>
      </div>
      <span id="status-badge" style="font-size:12px;font-weight:700;padding:6px 12px;border-radius:999px;background:#18181d;border:1px solid #3f3f46;">Oczekuje na potwierdzenie</span>
    </div>

    <div class="compare">
      <div class="side">
        <div class="k">Poprzednie IP</div>
        <div class="ip" id="old-ip">—</div>
        <div class="row" id="old-country">—</div>
        <div class="row" id="old-isp">—</div>
        <div class="row" id="old-score" style="font-weight:700;">—</div>
      </div>
      <div style="display:flex;align-items:center;font-size:26px;color:#f59e0b;font-weight:900;">➜</div>
      <div class="side new">
        <div class="k">Nowe IP (Wykryte)</div>
        <div class="ip" id="new-ip">—</div>
        <div class="row" id="new-country">—</div>
        <div class="row" id="new-isp">—</div>
        <div class="row" id="new-score" style="font-weight:800;">—</div>
      </div>
    </div>

    <div class="factors">
      <div class="k" style="margin-bottom:4px;">Szczegóły Fraud Analytics nowego IP</div>
      <div id="factors-body" style="display:flex;flex-direction:column;gap:8px;">Ładowanie...</div>
    </div>

    <div class="actions">
      <button class="btn-ok" id="btn-confirm" onclick="confirmChange()">✅ Akceptuję nowe IP — odblokuj wszystkie karty i przejdź dalej</button>
      <button class="btn-ref" onclick="refreshProxy()">🔄 Odśwież Proxy (Pobierz nowe IP)</button>
      <button class="btn-start" onclick="window.location.href='http://127.0.0.1:{gport}/start?profileId=' + encodeURIComponent(PROFILE_ID)">🏠 Strona startowa IP</button>
    </div>
  </div>

  <script>
    const PROFILE_ID = {pid_json};

    async function loadState() {{
      const res = await fetch('/api/ip-state?profileId=' + encodeURIComponent(PROFILE_ID));
      const data = await res.json();
      const pending = data.pendingChange;
      if (!pending) {{
        document.getElementById('status-badge').textContent = '✅ Brak oczekującej zmiany IP';
        if (data.latestIp) {{
          document.getElementById('new-ip').textContent = data.latestIp.ip;
          document.getElementById('new-country').textContent = data.latestIp.countryName + ' (' + data.latestIp.countryCode + ')';
          document.getElementById('new-isp').textContent = data.latestIp.isp + ' • ' + data.latestIp.asn;
          document.getElementById('new-score').textContent = 'Fraud Score: ' + data.latestIp.fraudScore + '/100';
        }}
        return;
      }}
      const o = pending.oldReport;
      const n = pending.newReport;
      document.getElementById('status-badge').textContent = pending.confirmed ? '✅ Potwierdzono' : '⏳ Wymaga potwierdzenia';

      document.getElementById('old-ip').textContent = o.ip;
      document.getElementById('old-country').textContent = o.countryName + ' (' + o.countryCode + ') • ' + (o.city || '');
      document.getElementById('old-isp').textContent = (o.isp || '—') + ' ' + (o.asn || '');
      document.getElementById('old-score').textContent = 'Fraud Score: ' + o.fraudScore + '/100';

      document.getElementById('new-ip').textContent = n.ip;
      document.getElementById('new-country').textContent = n.countryName + ' (' + n.countryCode + ') • ' + (n.city || '');
      document.getElementById('new-isp').textContent = (n.isp || '—') + ' ' + (n.asn || '');
      document.getElementById('new-score').textContent = 'Fraud Score: ' + n.fraudScore + '/100 (' + (n.riskLevel || '').toUpperCase() + ')';
      document.getElementById('new-score').style.color = n.fraudScore >= 60 ? '#f87171' : n.fraudScore >= 30 ? '#fbbf24' : '#34d399';

      document.getElementById('factors-body').innerHTML = (n.factors || []).map((f) => `
        <div class="factor">
          <span>${{f.label}}</span>
          <strong style="font-family:monospace;color:${{f.severity === 'high' ? '#f87171' : f.severity === 'warn' ? '#fbbf24' : '#34d399'}}">${{f.points > 0 ? '+' + f.points : f.points}} pkt</strong>
        </div>
      `).join('');
    }}

    async function confirmChange() {{
      await fetch('/api/confirm-ip-change?profileId=' + encodeURIComponent(PROFILE_ID), {{ method: 'POST' }});
      await loadState();
      document.getElementById('btn-confirm').textContent = '✅ Potwierdzono! Możesz wrócić do przeglądania.';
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
