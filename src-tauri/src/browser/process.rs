use std::collections::HashMap;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::process::Child;
use tokio::sync::Mutex;

use crate::browser::cdp::{spawn_cdp_supervisor, CdpCommandSender, CdpSupervisorHandle};
use crate::browser::cookies::save_cookie_snapshot;
use crate::browser::fingerprint::{
    build_cli_arguments, create_proxy_auth_extension, detect_chromium_executable,
    sync_fingerprint_with_executable,
};
use crate::browser::guardian::{
    align_fingerprint_to_proxy_geo, resolve_https_proxy_geo_fast, resolve_proxy_geo_fast,
    GuardianProxyMeta, GuardianService,
};
use crate::browser::proxy_bridge::{start_proxy_bridge, ProxyBridgeHandle, UpstreamProxyConfig};
use crate::browser::shield::create_shield_extension;
use crate::models::{FingerprintConfig, WebRtcPolicy};

pub enum LaunchProxyMode<'a> {
    None,
    Bridge {
        cfg: UpstreamProxyConfig,
        meta: GuardianProxyMeta,
    },
    HttpsDirect {
        proxy_url: &'a str,
        auth: Option<(&'a str, &'a str)>,
        meta: GuardianProxyMeta,
    },
}

pub struct ActiveSession {
    pub pid: u32,
    pub port: u16,
    pub started_at: Instant,
    pub child: Child,
    pub profile_dir: PathBuf,
    pub proxy_bridge: Option<ProxyBridgeHandle>,
    pub cdp_supervisor: CdpSupervisorHandle,
    pub disconnected_since: Option<Instant>,
}

async fn teardown_session(
    guardian: Option<&Arc<GuardianService>>,
    profile_id: &str,
    mut session: ActiveSession,
    snapshot_cookies: bool,
    kill_child: bool,
) -> u64 {
    let duration = session.started_at.elapsed().as_secs();

    if snapshot_cookies {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(1200), async {
            if let Ok(cookies) = session.cdp_supervisor.cmd_sender.get_cookies().await {
                let _ = save_cookie_snapshot(&session.profile_dir, &cookies).await;
            }
        })
        .await;
    }

    session.cdp_supervisor.stop();
    if let Some(ref mut bridge) = session.proxy_bridge {
        bridge.stop();
    }
    if let Some(g) = guardian {
        g.unregister_session(profile_id).await;
    }
    if kill_child {
        let _ = session.child.kill().await;
    }
    let _ = tokio::fs::remove_file(session.profile_dir.join(".lock")).await;
    duration
}

#[derive(Clone)]
pub struct ProcessManager {
    sessions: Arc<Mutex<HashMap<String, ActiveSession>>>,
    guardian: Option<Arc<GuardianService>>,
}

impl ProcessManager {
    pub fn new(guardian: Option<Arc<GuardianService>>) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            guardian,
        }
    }

    pub fn find_free_port() -> Result<u16, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("Failed to bind TCP listener for port allocation: {}", e))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed to read local address: {}", e))?
            .port();
        drop(listener);
        Ok(port)
    }

    pub async fn launch_profile(
        &self,
        profile_id: &str,
        profile_name: &str,
        fp: &FingerprintConfig,
        proxy_mode: LaunchProxyMode<'_>,
    ) -> Result<(u32, u16), String> {
        // Reap if previous browser session already closed before relaunching
        let existing_dead = {
            let mut sessions = self.sessions.lock().await;
            if let Some(existing) = sessions.get_mut(profile_id) {
                let exited = existing.child.try_wait().is_ok_and(|s| s.is_some())
                    || (existing.cdp_supervisor.is_disconnected()
                        && existing.started_at.elapsed() >= std::time::Duration::from_secs(4));
                if exited {
                    sessions.remove(profile_id)
                } else {
                    return Err("Profile is already running".to_string());
                }
            } else {
                None
            }
        };
        if let Some(dead) = existing_dead {
            teardown_session(self.guardian.as_ref(), profile_id, dead, false, true).await;
        }

        let mut sessions = self.sessions.lock().await;
        if sessions.contains_key(profile_id) {
            return Err("Profile is already running".to_string());
        }

        let exe_path = detect_chromium_executable(Some(&fp.browser_type))
            .ok_or_else(|| format!("Browser engine {:?} not found on this system (Chrome, Edge, or Brave).", fp.browser_type))?;

        // Base directory: ~/.aether/profiles/{id}
        let mut profile_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        profile_dir.push(".aether");
        profile_dir.push("profiles");
        profile_dir.push(profile_id);

        let data_dir = profile_dir.join("data");
        tokio::fs::create_dir_all(&data_dir)
            .await
            .map_err(|e| format!("Failed to create user data directory: {}", e))?;

        // Clean stale lockfiles
        let lock_file = profile_dir.join(".lock");
        if lock_file.exists() {
            let _ = tokio::fs::remove_file(&lock_file).await;
        }
        let singleton_lock = data_dir.join("SingletonLock");
        if singleton_lock.exists() {
            let _ = tokio::fs::remove_file(&singleton_lock).await;
        }
        let chromium_lock = data_dir.join("lockfile");
        if chromium_lock.exists() {
            let _ = tokio::fs::remove_file(&chromium_lock).await;
        }

        let has_proxy = !matches!(proxy_mode, LaunchProxyMode::None);
        let mut effective_fp = sync_fingerprint_with_executable(fp, &exe_path);
        if has_proxy {
            let geo_opt = match &proxy_mode {
                LaunchProxyMode::Bridge { cfg, .. } => resolve_proxy_geo_fast(cfg).await,
                LaunchProxyMode::HttpsDirect { proxy_url, auth, .. } => {
                    resolve_https_proxy_geo_fast(proxy_url, *auth).await
                }
                LaunchProxyMode::None => None,
            };
            if let Some(geo) = geo_opt {
                tracing::info!(
                    "Aligned profile {} runtime geo to proxy exit {} ({}, tz={})",
                    profile_id,
                    geo.country_code,
                    geo.latitude
                        .zip(geo.longitude)
                        .map(|(a, b)| format!("{:.2},{:.2}", a, b))
                        .unwrap_or_else(|| "no-coords".to_string()),
                    geo.timezone
                );
                align_fingerprint_to_proxy_geo(&mut effective_fp, &geo);
            }
        }
        let fp = &effective_fp;

        let guardian_port = self.guardian.as_ref().map(|g| g.port);
        let start_url_string = guardian_port
            .map(|gp| format!("http://127.0.0.1:{}/start?profileId={}", gp, profile_id));

        // Pre-configure Chromium / Brave Default Preferences safely
        let default_dir = data_dir.join("Default");
        let _ = tokio::fs::create_dir_all(&default_dir).await;
        let prefs_file = default_dir.join("Preferences");
        let mut prefs_data: serde_json::Value = if prefs_file.exists() {
            if let Ok(content) = tokio::fs::read_to_string(&prefs_file).await {
                serde_json::from_str(&content).unwrap_or_else(|_| serde_json::json!({}))
            } else {
                serde_json::json!({})
            }
        } else {
            serde_json::json!({})
        };

        if !prefs_data.is_object() {
            prefs_data = serde_json::json!({});
        }

        let enforce_strict_webrtc = has_proxy || fp.webrtc_policy != WebRtcPolicy::Default;
        if enforce_strict_webrtc {
            prefs_data["webrtc"] = serde_json::json!({
                "ip_handling_policy": "disable_non_proxied_udp",
                "multiple_routes_enabled": false,
                "nonproxied_udp_enabled": false
            });
        } else {
            prefs_data["webrtc"] = serde_json::json!({
                "ip_handling_policy": "default_public_interface_only"
            });
        }

        prefs_data["dns_over_https"] = serde_json::json!({ "mode": "off" });
        prefs_data["net"] = serde_json::json!({ "network_prediction_options": 2 });
        prefs_data["enable_do_not_track"] = serde_json::json!(fp.do_not_track);

        if let Some(intl) = prefs_data.get_mut("intl").and_then(|v| v.as_object_mut()) {
            intl.insert("accept_languages".to_string(), serde_json::json!(fp.language));
        } else {
            prefs_data["intl"] = serde_json::json!({ "accept_languages": fp.language });
        }

        if let Some(prof) = prefs_data.get_mut("profile").and_then(|v| v.as_object_mut()) {
            prof.insert("exit_type".to_string(), serde_json::json!("Normal"));
            prof.insert("exited_cleanly".to_string(), serde_json::json!(true));
            prof.insert("cookie_controls_mode".to_string(), serde_json::json!(0));
        } else {
            prefs_data["profile"] = serde_json::json!({
                "exit_type": "Normal",
                "exited_cleanly": true,
                "cookie_controls_mode": 0
            });
        }

        if fp.geolocation.mode == "block" {
            if let Some(prof) = prefs_data.get_mut("profile").and_then(|v| v.as_object_mut()) {
                prof.insert(
                    "default_content_setting_values".to_string(),
                    serde_json::json!({ "geolocation": 2 }),
                );
            }
        }

        prefs_data["brave"] = serde_json::json!({
            "shields": { "stats": false },
            "brave_news": { "enabled": false },
            "brave_ads": { "enabled": false },
            "today": { "enabled": false },
            "p3a": { "enabled": false },
            "wallet": { "enabled": false }
        });
        prefs_data["safebrowsing"] = serde_json::json!({ "enabled": false });
        prefs_data["background_mode"] = serde_json::json!({ "enabled": false });

        // Force Aether Guardian Startup Page on every browser launch (even for existing profiles)
        if let Some(ref su) = start_url_string {
            prefs_data["homepage"] = serde_json::json!(su);
            prefs_data["homepage_is_newtabpage"] = serde_json::json!(false);
            prefs_data["session"] = serde_json::json!({
                "restore_on_startup": 4,
                "startup_urls": [su]
            });
        }

        if let Ok(serialized) = serde_json::to_string_pretty(&prefs_data) {
            let _ = tokio::fs::write(&prefs_file, serialized).await;
        }

        // Start local proxy bridge so proxies can also be rotated or hot-swapped live inside the browser
        let mut bridge_handle: Option<ProxyBridgeHandle> = None;
        let mut ext_dirs: Vec<PathBuf> = Vec::new();
        let proxy_arg_str: Option<String>;
        let proxy_meta_opt: Option<GuardianProxyMeta>;

        match proxy_mode {
            LaunchProxyMode::None => {
                let handle = start_proxy_bridge(None).await?;
                proxy_arg_str = Some(format!("http://127.0.0.1:{}", handle.local_port));
                bridge_handle = Some(handle);
                proxy_meta_opt = None;
            }
            LaunchProxyMode::Bridge { cfg, meta } => {
                let handle = start_proxy_bridge(Some(cfg)).await?;
                proxy_arg_str = Some(format!("http://127.0.0.1:{}", handle.local_port));
                tracing::info!(
                    "Started leak-proof local proxy bridge on 127.0.0.1:{} for profile {}",
                    handle.local_port,
                    profile_id
                );
                bridge_handle = Some(handle);
                proxy_meta_opt = Some(meta);
            }
            LaunchProxyMode::HttpsDirect { proxy_url, auth, meta } => {
                proxy_arg_str = Some(proxy_url.to_string());
                if let Some((u, p)) = auth {
                    if let Ok(ext) = create_proxy_auth_extension(&profile_dir, u, p).await {
                        ext_dirs.push(ext);
                    }
                }
                proxy_meta_opt = Some(meta);
            }
        }

        // Always generate MV3 Aether Fingerprint & IP Guardian Shield extension
        match create_shield_extension(&profile_dir, profile_id, fp, has_proxy, guardian_port).await {
            Ok(shield_ext) => ext_dirs.push(shield_ext),
            Err(e) => tracing::warn!("Could not write MV3 shield extension (CDP fallback still active): {}", e),
        }

        let port = Self::find_free_port()?;
        let args = build_cli_arguments(
            &data_dir,
            port,
            fp,
            proxy_arg_str.as_deref(),
            &ext_dirs,
            start_url_string.as_deref(),
        );

        tracing::info!(
            "Spawning browser executable {:?} with data dir {:?} on port {}",
            exe_path,
            data_dir,
            port
        );

        // Register Guardian session BEFORE spawning browser so /start is ready from millisecond 0
        if let Some(ref guardian) = self.guardian {
            let shared_cfg = bridge_handle.as_ref().map(|b| Arc::clone(&b.shared_cfg));
            let epoch = bridge_handle.as_ref().map(|b| Arc::clone(&b.epoch));
            guardian
                .register_session(
                    profile_id.to_string(),
                    profile_name.to_string(),
                    fp.clone(),
                    shared_cfg,
                    epoch,
                    CdpCommandSender::placeholder(),
                    proxy_meta_opt,
                )
                .await;
        }

        let mut cmd = tokio::process::Command::new(&exe_path);
        cmd.args(&args)
            .env("TZ", &fp.timezone)
            .env("LANG", &fp.language);

        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn browser process: {}", e))?;

        let pid = child
            .id()
            .ok_or_else(|| "Failed to retrieve process ID from spawned child".to_string())?;

        let _ = tokio::fs::write(&lock_file, pid.to_string()).await;

        let cdp_supervisor = spawn_cdp_supervisor(
            port,
            profile_id.to_string(),
            profile_dir.clone(),
            fp.clone(),
            has_proxy,
            start_url_string,
        );

        if let Some(ref guardian) = self.guardian {
            guardian
                .set_cdp_sender(profile_id, cdp_supervisor.cmd_sender.clone())
                .await;
        }

        let session = ActiveSession {
            pid,
            port,
            started_at: Instant::now(),
            child,
            profile_dir,
            proxy_bridge: bridge_handle,
            cdp_supervisor,
            disconnected_since: None,
        };

        sessions.insert(profile_id.to_string(), session);

        Ok((pid, port))
    }

    pub async fn stop_profile(&self, profile_id: &str) -> Result<u64, String> {
        let removed = {
            let mut sessions = self.sessions.lock().await;
            sessions.remove(profile_id)
        };

        if let Some(session) = removed {
            let duration =
                teardown_session(self.guardian.as_ref(), profile_id, session, true, true).await;
            Ok(duration)
        } else {
            Err("Profile is not actively running".to_string())
        }
    }

    pub async fn get_active_cdp_sender(&self, profile_id: &str) -> Option<CdpCommandSender> {
        if !self.is_running(profile_id).await {
            return None;
        }
        let sessions = self.sessions.lock().await;
        sessions
            .get(profile_id)
            .map(|s| s.cdp_supervisor.cmd_sender.clone())
    }

    pub async fn has_active_sessions(&self) -> bool {
        !self.sessions.lock().await.is_empty()
    }

    /// Reaps any browser profiles whose process exited or whose CDP window session closed cleanly.
    /// Returns `(profile_id, runtime_secs)` for each exited session.
    pub async fn reap_exited_sessions(&self) -> Vec<(String, u64)> {
        let mut to_reap: Vec<(String, ActiveSession, bool)> = Vec::new();
        {
            let mut sessions = self.sessions.lock().await;
            let mut dead_keys: Vec<(String, bool)> = Vec::new();

            for (pid, sess) in sessions.iter_mut() {
                if sess.child.try_wait().is_ok_and(|s| s.is_some()) {
                    dead_keys.push((pid.clone(), false));
                    continue;
                }

                // Fallback: if Chromium disconnected its browser-level CDP server (e.g. last window closed
                // via X, or Browser.close sent after all page targets closed) and stays idle >1.2s, reap it.
                if sess.cdp_supervisor.is_disconnected()
                    && sess.started_at.elapsed() >= std::time::Duration::from_secs(4)
                {
                    let marked_at = sess.disconnected_since.get_or_insert_with(Instant::now);
                    if marked_at.elapsed() >= std::time::Duration::from_millis(1200) {
                        dead_keys.push((pid.clone(), true));
                    }
                } else {
                    sess.disconnected_since = None;
                }
            }

            for (pid, force_kill) in dead_keys {
                if let Some(sess) = sessions.remove(&pid) {
                    to_reap.push((pid, sess, force_kill));
                }
            }
        }

        let mut results = Vec::with_capacity(to_reap.len());
        for (pid, sess, force_kill) in to_reap {
            let duration =
                teardown_session(self.guardian.as_ref(), &pid, sess, false, force_kill).await;
            results.push((pid, duration));
        }
        results
    }

    pub async fn is_running(&self, profile_id: &str) -> bool {
        let dead_opt = {
            let mut sessions = self.sessions.lock().await;
            if let Some(session) = sessions.get_mut(profile_id) {
                let exited = session.child.try_wait().is_ok_and(|s| s.is_some());
                let cdp_dead = session.cdp_supervisor.is_disconnected()
                    && session.started_at.elapsed() >= std::time::Duration::from_secs(4)
                    && session
                        .disconnected_since
                        .get_or_insert_with(Instant::now)
                        .elapsed()
                        >= std::time::Duration::from_millis(1200);

                if exited || cdp_dead {
                    sessions.remove(profile_id).map(|s| (s, cdp_dead && !exited))
                } else {
                    return true;
                }
            } else {
                return false;
            }
        };

        if let Some((dead, force_kill)) = dead_opt {
            teardown_session(self.guardian.as_ref(), profile_id, dead, false, force_kill).await;
        }
        false
    }

    pub async fn get_session_info(&self, profile_id: &str) -> Option<(u32, u16, u64)> {
        let sessions = self.sessions.lock().await;
        sessions.get(profile_id).map(|s| {
            (
                s.pid,
                s.port,
                s.started_at.elapsed().as_secs(),
            )
        })
    }
}
