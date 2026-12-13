use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use crate::browser::cookies::{
    cookies_from_cdp_response, take_pending_cookies, to_cdp_cookie_param, BrowserCookie,
};
use crate::browser::shield::{
    build_user_agent_metadata_value, generate_spoof_js, primary_locale,
};
use crate::models::{FingerprintConfig, OsType};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTabInfo {
    pub target_id: String,
    pub title: String,
    pub url: String,
}

pub fn normalize_navigation_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("file:")
    {
        return Err("Unsupported or unsafe URL scheme".to_string());
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Ok(trimmed.to_string())
    } else if trimmed.contains("://") {
        Err("Only http:// and https:// URLs are supported".to_string())
    } else {
        Ok(format!("https://{}", trimmed))
    }
}

enum CdpCommand {
    OpenTab(String),
    UpdateGeo(FingerprintConfig),
    Call {
        method: String,
        params: Value,
        use_page_session: bool,
        reply_tx: oneshot::Sender<Result<Value, String>>,
    },
}

#[derive(Clone)]
pub struct CdpCommandSender {
    tx: mpsc::UnboundedSender<CdpCommand>,
}

impl CdpCommandSender {
    pub fn placeholder() -> Self {
        let (tx, _rx) = mpsc::unbounded_channel();
        Self { tx }
    }

    pub fn open_tab(&self, url: &str) {
        let _ = self.tx.send(CdpCommand::OpenTab(url.to_string()));
    }

    pub fn update_geo(&self, fp: FingerprintConfig) {
        let _ = self.tx.send(CdpCommand::UpdateGeo(fp));
    }

    async fn call_raw(
        &self,
        method: &str,
        params: Value,
        use_page_session: bool,
    ) -> Result<Value, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(CdpCommand::Call {
                method: method.to_string(),
                params,
                use_page_session,
                reply_tx,
            })
            .map_err(|_| "CDP supervisor channel is not connected".to_string())?;

        tokio::time::timeout(Duration::from_secs(8), reply_rx)
            .await
            .map_err(|_| format!("CDP command {} timed out", method))?
            .map_err(|_| format!("CDP command {} cancelled", method))?
    }

    pub async fn get_cookies(&self) -> Result<Vec<BrowserCookie>, String> {
        let val = match self.call_raw("Storage.getCookies", json!({}), false).await {
            Ok(v) => v,
            Err(_) => self.call_raw("Network.getAllCookies", json!({}), true).await?,
        };
        Ok(cookies_from_cdp_response(&val))
    }

    async fn send_cookie_batch(&self, params: &[Value]) -> Result<(), String> {
        let payload = json!({ "cookies": params });
        match self.call_raw("Storage.setCookies", payload.clone(), false).await {
            Ok(_) => Ok(()),
            Err(_) => {
                self.call_raw("Network.setCookies", payload, true).await?;
                Ok(())
            }
        }
    }

    pub async fn set_cookies(&self, cookies: &[BrowserCookie]) -> Result<(usize, usize), String> {
        if cookies.is_empty() {
            return Ok((0, 0));
        }
        let params: Vec<Value> = cookies.iter().map(to_cdp_cookie_param).collect();
        if self.send_cookie_batch(&params).await.is_ok() {
            return Ok((params.len(), 0));
        }
        if params.len() == 1 {
            return Err("Chromium rejected cookie payload".to_string());
        }
        // Fallback: isolate individual bad cookies so valid cookies still succeed
        let mut imported = 0usize;
        let mut skipped = 0usize;
        for single in params {
            if self.send_cookie_batch(&[single]).await.is_ok() {
                imported += 1;
            } else {
                skipped += 1;
            }
        }
        Ok((imported, skipped))
    }

    pub async fn clear_cookies(&self) -> Result<(), String> {
        match self.call_raw("Storage.clearCookies", json!({}), false).await {
            Ok(_) => Ok(()),
            Err(_) => {
                self.call_raw("Network.clearBrowserCookies", json!({}), true)
                    .await?;
                Ok(())
            }
        }
    }

    pub async fn list_tabs(&self) -> Result<Vec<BrowserTabInfo>, String> {
        let val = self.call_raw("Target.getTargets", json!({}), false).await?;
        let Some(infos) = val.get("targetInfos").and_then(|v| v.as_array()) else {
            return Ok(Vec::new());
        };
        let mut tabs = Vec::new();
        for info in infos {
            if info.get("type").and_then(|t| t.as_str()) != Some("page") {
                continue;
            }
            let Some(target_id) = info.get("targetId").and_then(|t| t.as_str()) else {
                continue;
            };
            let url = info
                .get("url")
                .and_then(|u| u.as_str())
                .unwrap_or("")
                .to_string();
            if url.starts_with("devtools://") || url.starts_with("chrome-extension://") {
                continue;
            }
            let title = info
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            tabs.push(BrowserTabInfo {
                target_id: target_id.to_string(),
                title,
                url,
            });
        }
        Ok(tabs)
    }

    pub async fn open_tab_async(&self, raw_url: &str) -> Result<String, String> {
        let clean_url = normalize_navigation_url(raw_url)?;
        let val = self
            .call_raw("Target.createTarget", json!({ "url": clean_url }), false)
            .await?;
        let tid = val
            .get("targetId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Ok(tid)
    }

    pub async fn activate_tab(&self, target_id: &str) -> Result<(), String> {
        self.call_raw(
            "Target.activateTarget",
            json!({ "targetId": target_id }),
            false,
        )
        .await?;
        Ok(())
    }

    pub async fn close_tab(&self, target_id: &str) -> Result<(), String> {
        self.call_raw(
            "Target.closeTarget",
            json!({ "targetId": target_id }),
            false,
        )
        .await?;
        Ok(())
    }
}

struct DisconnectGuard(Arc<AtomicBool>);

impl Drop for DisconnectGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub struct CdpSupervisorHandle {
    shutdown_tx: Option<oneshot::Sender<()>>,
    pub cmd_sender: CdpCommandSender,
    disconnected: Arc<AtomicBool>,
}

impl CdpSupervisorHandle {
    pub fn open_tab(&self, url: &str) {
        self.cmd_sender.open_tab(url);
    }

    pub fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for CdpSupervisorHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn nav_platform_str(os_type: &OsType) -> &'static str {
    match os_type {
        OsType::Windows => "Win32",
        OsType::Macos => "MacIntel",
        OsType::Linux => "Linux x86_64",
    }
}

pub fn spawn_cdp_supervisor(
    port: u16,
    profile_id: String,
    profile_dir: PathBuf,
    mut fp: FingerprintConfig,
    proxy_active: bool,
    start_url: Option<String>,
) -> CdpSupervisorHandle {
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<CdpCommand>();
    let disconnected = Arc::new(AtomicBool::new(false));
    let disconnected_worker = Arc::clone(&disconnected);

    tokio::spawn(async move {
        let _guard = DisconnectGuard(disconnected_worker);

        let client = match reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
        {
            Ok(c) => c,
            Err(_) => return,
        };

        let version_url = format!("http://127.0.0.1:{}/json/version", port);
        let mut ws_url: Option<String> = None;

        for _ in 0..50 {
            if shutdown_rx.try_recv().is_ok() {
                return;
            }
            if let Ok(resp) = client.get(&version_url).send().await {
                if let Ok(val) = resp.json::<Value>().await {
                    if let Some(u) = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                        ws_url = Some(u.to_string());
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }

        let Some(ws_url) = ws_url else {
            tracing::warn!("CDP endpoint did not respond on port {} for profile {}", port, profile_id);
            return;
        };

        let Ok((mut ws_stream, _)) = connect_async(&ws_url).await else {
            tracing::warn!("Failed to connect CDP WebSocket at {}", ws_url);
            return;
        };

        let mut spoof_js = generate_spoof_js(&profile_id, &fp, proxy_active);
        let mut ua_meta = build_user_agent_metadata_value(&fp);
        let mut nav_platform = nav_platform_str(&fp.os_type);
        let mut locale = primary_locale(&fp.language);

        let mut next_id: i64 = 1;

        // Discover existing targets & auto-attach to every new page/tab without Runtime.enable
        let init_msgs = [
            make_cdp_cmd(&mut next_id, "Target.setDiscoverTargets", json!({ "discover": true }), None),
            make_cdp_cmd(
                &mut next_id,
                "Target.setAutoAttach",
                json!({
                    "autoAttach": true,
                    "waitForDebuggerOnStart": false,
                    "flatten": true
                }),
                None,
            ),
            make_cdp_cmd(&mut next_id, "Target.getTargets", json!({}), None),
        ];

        for txt in init_msgs {
            if ws_stream.send(Message::Text(txt.into())).await.is_err() {
                return;
            }
        }

        let get_targets_id = 3;
        let mut startup_navigated = false;
        let mut pending_cookies_injected = false;
        let mut active_page_session: Option<String> = None;
        let mut page_sessions: HashSet<String> = HashSet::new();
        let mut pending_calls: HashMap<i64, oneshot::Sender<Result<Value, String>>> = HashMap::new();
        let mut page_targets: HashSet<String> = HashSet::new();
        let mut saw_any_page = false;
        let mut empty_since: Option<tokio::time::Instant> = None;
        let mut verify_targets_req_id: Option<i64> = None;
        let mut close_check_tick = tokio::time::interval(Duration::from_millis(650));

        let is_user_page = |info: &Value| -> Option<String> {
            if info.get("type").and_then(|t| t.as_str()) != Some("page") {
                return None;
            }
            let tid = info.get("targetId").and_then(|t| t.as_str())?;
            let url = info.get("url").and_then(|u| u.as_str()).unwrap_or("");
            if url.starts_with("devtools://") || url.starts_with("chrome-extension://") {
                return None;
            }
            Some(tid.to_string())
        };

        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    tracing::debug!("Shutting down CDP supervisor for profile {}", profile_id);
                    break;
                }
                _ = close_check_tick.tick() => {
                    if saw_any_page
                        && page_targets.is_empty()
                        && verify_targets_req_id.is_none()
                        && empty_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(850))
                    {
                        let req_id = next_id;
                        verify_targets_req_id = Some(req_id);
                        let check_cmd = make_cdp_cmd(&mut next_id, "Target.getTargets", json!({}), None);
                        if ws_stream.send(Message::Text(check_cmd.into())).await.is_err() {
                            break;
                        }
                    }
                }
                Some(cmd) = cmd_rx.recv() => {
                    match cmd {
                        CdpCommand::OpenTab(url) => {
                            let create_cmd = make_cdp_cmd(
                                &mut next_id,
                                "Target.createTarget",
                                json!({ "url": url }),
                                None,
                            );
                            if ws_stream.send(Message::Text(create_cmd.into())).await.is_err() {
                                break;
                            }
                        }
                        CdpCommand::UpdateGeo(next_fp) => {
                            fp = next_fp;
                            spoof_js = generate_spoof_js(&profile_id, &fp, proxy_active);
                            ua_meta = build_user_agent_metadata_value(&fp);
                            nav_platform = nav_platform_str(&fp.os_type);
                            locale = primary_locale(&fp.language);
                            for sid in &page_sessions {
                                let cmds = build_target_spoof_commands(
                                    &mut next_id,
                                    sid,
                                    &fp,
                                    &ua_meta,
                                    nav_platform,
                                    &locale,
                                    &spoof_js,
                                );
                                for c in cmds {
                                    let _ = ws_stream.send(Message::Text(c.into())).await;
                                }
                            }
                        }
                        CdpCommand::Call { method, params, use_page_session, reply_tx } => {
                            let sid_opt = if use_page_session {
                                match active_page_session.as_deref() {
                                    Some(s) => Some(s),
                                    None => {
                                        let _ = reply_tx.send(Err("No active page session attached".to_string()));
                                        continue;
                                    }
                                }
                            } else {
                                None
                            };
                            let req_id = next_id;
                            let msg_txt = make_cdp_cmd(&mut next_id, &method, params, sid_opt);
                            pending_calls.insert(req_id, reply_tx);
                            if ws_stream.send(Message::Text(msg_txt.into())).await.is_err() {
                                if let Some(tx) = pending_calls.remove(&req_id) {
                                    let _ = tx.send(Err("CDP WebSocket closed".to_string()));
                                }
                                break;
                            }
                        }
                    }
                }
                frame = ws_stream.next() => {
                    let Some(Ok(msg)) = frame else {
                        break;
                    };
                    let Message::Text(text) = msg else {
                        continue;
                    };
                    let Ok(val) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };

                    // Verify response when checking if last browser window closed
                    if verify_targets_req_id.is_some() && val.get("id").and_then(|v| v.as_i64()) == verify_targets_req_id {
                        verify_targets_req_id = None;
                        let mut live_count = 0usize;
                        if let Some(infos) = val.pointer("/result/targetInfos").and_then(|v| v.as_array()) {
                            for info in infos {
                                if let Some(tid) = is_user_page(info) {
                                    live_count += 1;
                                    page_targets.insert(tid);
                                }
                            }
                        }
                        if live_count == 0 {
                            tracing::info!("All page targets closed for profile {}; closing browser session", profile_id);
                            let close_cmd = make_cdp_cmd(&mut next_id, "Browser.close", json!({}), None);
                            let _ = ws_stream.send(Message::Text(close_cmd.into())).await;
                            break;
                        } else {
                            empty_since = None;
                        }
                        continue;
                    }

                    // Resolve awaiting RPC command if present
                    if let Some(resp_id) = val.get("id").and_then(|v| v.as_i64()) {
                        if let Some(tx) = pending_calls.remove(&resp_id) {
                            if let Some(err_val) = val.get("error") {
                                let msg = err_val
                                    .get("message")
                                    .and_then(|m| m.as_str())
                                    .unwrap_or("Unknown CDP error")
                                    .to_string();
                                let _ = tx.send(Err(msg));
                            } else {
                                let res = val.get("result").cloned().unwrap_or_else(|| json!({}));
                                let _ = tx.send(Ok(res));
                            }
                            continue;
                        }
                    }

                    // Handle Target.getTargets response to attach to initial page tab(s)
                    if val.get("id").and_then(|v| v.as_i64()) == Some(get_targets_id) {
                        if let Some(infos) = val.pointer("/result/targetInfos").and_then(|v| v.as_array()) {
                            for info in infos {
                                if let Some(tid) = is_user_page(info) {
                                    saw_any_page = true;
                                    page_targets.insert(tid.clone());
                                    empty_since = None;
                                    let attach = make_cdp_cmd(
                                        &mut next_id,
                                        "Target.attachToTarget",
                                        json!({ "targetId": tid, "flatten": true }),
                                        None,
                                    );
                                    let _ = ws_stream.send(Message::Text(attach.into())).await;
                                }
                            }
                        }
                        continue;
                    }

                    let method_name = val.get("method").and_then(|m| m.as_str()).unwrap_or("");

                    if method_name == "Target.targetCreated" {
                        if let Some(info) = val.pointer("/params/targetInfo") {
                            if let Some(tid) = is_user_page(info) {
                                saw_any_page = true;
                                page_targets.insert(tid);
                                empty_since = None;
                            }
                        }
                        continue;
                    }

                    if method_name == "Target.targetDestroyed" {
                        if let Some(tid) = val.pointer("/params/targetId").and_then(|t| t.as_str()) {
                            if page_targets.remove(tid) && saw_any_page && page_targets.is_empty() {
                                empty_since = Some(tokio::time::Instant::now());
                            }
                        }
                        continue;
                    }

                    if method_name == "Target.detachedFromTarget" {
                        if let Some(sid) = val.pointer("/params/sessionId").and_then(|s| s.as_str()) {
                            page_sessions.remove(sid);
                            if active_page_session.as_deref() == Some(sid) {
                                active_page_session = None;
                            }
                        }
                        continue;
                    }

                    // Whenever any page target attaches, apply native C++ Emulation overrides + document_start shield
                    if method_name == "Target.attachedToTarget" {
                        if let Some(info) = val.pointer("/params/targetInfo") {
                            if let Some(tid) = is_user_page(info) {
                                saw_any_page = true;
                                page_targets.insert(tid);
                                empty_since = None;
                            }
                        }
                        let target_type = val.pointer("/params/targetInfo/type").and_then(|t| t.as_str());
                        let is_page = target_type == Some("page");
                        let is_frame = target_type == Some("iframe");
                        let is_worker = matches!(
                            target_type,
                            Some("worker" | "shared_worker" | "service_worker")
                        );
                        if is_page || is_frame {
                            if let Some(sid) = val.pointer("/params/sessionId").and_then(|s| s.as_str()) {
                                page_sessions.insert(sid.to_string());
                                if is_page {
                                    active_page_session = Some(sid.to_string());

                                    // Inject queued cookies before any page loads
                                    if !pending_cookies_injected {
                                        pending_cookies_injected = true;
                                        let queued = take_pending_cookies(&profile_dir).await;
                                        if !queued.is_empty() {
                                            let params: Vec<Value> = queued.iter().map(to_cdp_cookie_param).collect();
                                            let set_cmd = make_cdp_cmd(
                                                &mut next_id,
                                                "Storage.setCookies",
                                                json!({ "cookies": params }),
                                                None,
                                            );
                                            let _ = ws_stream.send(Message::Text(set_cmd.into())).await;
                                        }
                                    }
                                }

                                let cmds = build_target_spoof_commands(
                                    &mut next_id,
                                    sid,
                                    &fp,
                                    &ua_meta,
                                    nav_platform,
                                    &locale,
                                    &spoof_js,
                                );
                                for c in cmds {
                                    if ws_stream.send(Message::Text(c.into())).await.is_err() {
                                        return;
                                    }
                                }

                                // Fallback: if Chromium opened its initial tab on about:blank or newtab, navigate it to Guardian Start Page
                                if is_page && !startup_navigated {
                                    if let Some(ref s_url) = start_url {
                                        let tab_url = val
                                            .pointer("/params/targetInfo/url")
                                            .and_then(|u| u.as_str())
                                            .unwrap_or("");
                                        if tab_url.is_empty()
                                            || tab_url == "about:blank"
                                            || tab_url.starts_with("chrome://newtab")
                                            || tab_url.starts_with("chrome://new-tab-page")
                                            || tab_url.starts_with("edge://newtab")
                                        {
                                            startup_navigated = true;
                                            let nav = make_cdp_cmd(
                                                &mut next_id,
                                                "Page.navigate",
                                                json!({ "url": s_url }),
                                                Some(sid),
                                            );
                                            let _ = ws_stream.send(Message::Text(nav.into())).await;
                                        } else if tab_url.starts_with("http://127.0.0.1") {
                                            startup_navigated = true;
                                        }
                                    }
                                }
                            }
                        } else if is_worker {
                            if let Some(sid) = val.pointer("/params/sessionId").and_then(|s| s.as_str()) {
                                let w_cmds = build_worker_spoof_commands(
                                    &mut next_id,
                                    sid,
                                    &fp,
                                    &ua_meta,
                                    nav_platform,
                                    &locale,
                                );
                                for c in w_cmds {
                                    let _ = ws_stream.send(Message::Text(c.into())).await;
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    CdpSupervisorHandle {
        shutdown_tx: Some(shutdown_tx),
        cmd_sender: CdpCommandSender { tx: cmd_tx },
        disconnected,
    }
}

fn make_cdp_cmd(next_id: &mut i64, method: &str, params: Value, session_id: Option<&str>) -> String {
    let id = *next_id;
    *next_id += 1;
    let mut msg = json!({
        "id": id,
        "method": method,
        "params": params
    });
    if let Some(sid) = session_id {
        msg["sessionId"] = json!(sid);
    }
    msg.to_string()
}

fn build_target_spoof_commands(
    next_id: &mut i64,
    session_id: &str,
    fp: &FingerprintConfig,
    ua_meta: &Value,
    nav_platform: &str,
    locale: &str,
    spoof_js: &str,
) -> Vec<String> {
    let mut make = |method: &str, params: Value| -> String {
        let id = *next_id;
        *next_id += 1;
        json!({
            "id": id,
            "sessionId": session_id,
            "method": method,
            "params": params
        })
        .to_string()
    };

    let mut out = vec![
        make("Page.enable", json!({})),
        make(
            "Target.setAutoAttach",
            json!({
                "autoAttach": true,
                "waitForDebuggerOnStart": false,
                "flatten": true
            }),
        ),
        make(
            "Emulation.setUserAgentOverride",
            json!({
                "userAgent": fp.user_agent,
                "acceptLanguage": fp.language,
                "platform": nav_platform,
                "userAgentMetadata": ua_meta
            }),
        ),
        make("Emulation.setTimezoneOverride", json!({ "timezoneId": fp.timezone })),
        make("Emulation.setLocaleOverride", json!({ "locale": locale })),
        make(
            "Emulation.setHardwareConcurrencyOverride",
            json!({ "hardwareConcurrency": fp.hardware_concurrency }),
        ),
        make(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({
                "source": spoof_js,
                "runImmediately": true
            }),
        ),
    ];

    if fp.geolocation.mode == "manual" {
        if let (Some(lat), Some(lon)) = (fp.geolocation.latitude, fp.geolocation.longitude) {
            out.push(make(
                "Emulation.setGeolocationOverride",
                json!({
                    "latitude": lat,
                    "longitude": lon,
                    "accuracy": fp.geolocation.accuracy.unwrap_or(45.0)
                }),
            ));
        }
    } else if fp.geolocation.mode == "block" {
        out.push(make("Emulation.setGeolocationOverride", json!({})));
    }

    out
}

fn build_worker_spoof_commands(
    next_id: &mut i64,
    session_id: &str,
    fp: &FingerprintConfig,
    ua_meta: &Value,
    nav_platform: &str,
    locale: &str,
) -> Vec<String> {
    let mut make = |method: &str, params: Value| -> String {
        let id = *next_id;
        *next_id += 1;
        json!({
            "id": id,
            "sessionId": session_id,
            "method": method,
            "params": params
        })
        .to_string()
    };

    vec![
        make(
            "Emulation.setUserAgentOverride",
            json!({
                "userAgent": fp.user_agent,
                "acceptLanguage": fp.language,
                "platform": nav_platform,
                "userAgentMetadata": ua_meta
            }),
        ),
        make("Emulation.setTimezoneOverride", json!({ "timezoneId": fp.timezone })),
        make("Emulation.setLocaleOverride", json!({ "locale": locale })),
        make(
            "Emulation.setHardwareConcurrencyOverride",
            json!({ "hardwareConcurrency": fp.hardware_concurrency }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_navigation_url() {
        assert_eq!(
            normalize_navigation_url("whoer.net").unwrap(),
            "https://whoer.net"
        );
        assert_eq!(
            normalize_navigation_url("  https://browserleaks.com/ip  ").unwrap(),
            "https://browserleaks.com/ip"
        );
        assert_eq!(
            normalize_navigation_url("http://127.0.0.1:8080/test").unwrap(),
            "http://127.0.0.1:8080/test"
        );
        assert!(normalize_navigation_url("").is_err());
        assert!(normalize_navigation_url("javascript:alert(1)").is_err());
        assert!(normalize_navigation_url("data:text/html,hi").is_err());
        assert!(normalize_navigation_url("file:///C:/Windows").is_err());
    }
}
