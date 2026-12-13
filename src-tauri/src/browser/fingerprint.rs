use std::path::{Path, PathBuf};
use crate::browser::shield::primary_locale;
use crate::models::{BrowserType, FingerprintConfig, WebRtcPolicy};

pub fn detect_chromium_executable(preferred_browser: Option<&BrowserType>) -> Option<PathBuf> {
    let brave_paths = [
        r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
        r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe",
    ];
    let chrome_paths = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];
    let edge_paths = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];

    let local_appdata = std::env::var("LOCALAPPDATA").ok();
    let program_files = std::env::var("ProgramFiles").ok();
    let program_files_x86 = std::env::var("ProgramFiles(x86)").ok();
    let program_w6432 = std::env::var("ProgramW6432").ok();

    let check_paths = |paths: &[&str]| -> Option<PathBuf> {
        for path in paths {
            let p = Path::new(path);
            if p.exists() {
                return Some(p.to_path_buf());
            }
        }
        None
    };

    let check_appdata = |subpath: &str| -> Option<PathBuf> {
        if let Some(ref lad) = local_appdata {
            let p = Path::new(lad).join(subpath);
            if p.exists() {
                return Some(p);
            }
        }
        None
    };

    let check_env_pf = |subpath: &str| -> Option<PathBuf> {
        for env_dir in [&program_files, &program_files_x86, &program_w6432] {
            if let Some(dir) = env_dir {
                let p = Path::new(dir).join(subpath);
                if p.exists() {
                    return Some(p);
                }
            }
        }
        None
    };

    let check_where = |cmd_name: &str| -> Option<PathBuf> {
        #[cfg(windows)]
        {
            if let Ok(output) = std::process::Command::new("where").arg(cmd_name).output() {
                if output.status.success() {
                    if let Ok(text) = String::from_utf8(output.stdout) {
                        for line in text.lines() {
                            let p = PathBuf::from(line.trim());
                            if p.exists() {
                                return Some(p);
                            }
                        }
                    }
                }
            }
        }
        None
    };

    let find_brave = || -> Option<PathBuf> {
        check_paths(&brave_paths)
            .or_else(|| check_appdata(r"BraveSoftware\Brave-Browser\Application\brave.exe"))
            .or_else(|| check_env_pf(r"BraveSoftware\Brave-Browser\Application\brave.exe"))
            .or_else(|| check_where("brave.exe"))
            .or_else(|| check_where("brave"))
    };

    let find_chrome = || -> Option<PathBuf> {
        check_paths(&chrome_paths)
            .or_else(|| check_appdata(r"Google\Chrome\Application\chrome.exe"))
            .or_else(|| check_env_pf(r"Google\Chrome\Application\chrome.exe"))
            .or_else(|| check_where("chrome.exe"))
            .or_else(|| check_where("chrome"))
    };

    let find_edge = || -> Option<PathBuf> {
        check_paths(&edge_paths)
            .or_else(|| check_appdata(r"Microsoft\Edge\Application\msedge.exe"))
            .or_else(|| check_env_pf(r"Microsoft\Edge\Application\msedge.exe"))
            .or_else(|| check_where("msedge.exe"))
            .or_else(|| check_where("msedge"))
    };

    // If a specific browser was selected by the user, prioritize it, then fallback gracefully!
    if let Some(pref) = preferred_browser {
        match pref {
            BrowserType::Brave => {
                if let Some(p) = find_brave() {
                    return Some(p);
                }
            }
            BrowserType::Chrome => {
                if let Some(p) = find_chrome() {
                    return Some(p);
                }
            }
            BrowserType::Edge => {
                if let Some(p) = find_edge() {
                    return Some(p);
                }
            }
        }
    }

    // Universal Fallback: test all available engines in order
    find_brave()
        .or_else(find_chrome)
        .or_else(find_edge)
}

pub fn parse_four_part_version(name: &str) -> Option<(u32, u32, u32, u32)> {
    let mut parts = name.split('.');
    let a = parts.next()?.parse::<u32>().ok()?;
    let b = parts.next()?.parse::<u32>().ok()?;
    let c = parts.next()?.parse::<u32>().ok()?;
    let d = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || a == 0 {
        return None;
    }
    Some((a, b, c, d))
}

/// Detects the installed Chromium major/full version from the binary directory layout on disk.
/// On Windows, Chrome, Brave, and Edge store a `<major>.<minor>.<build>.<patch>` folder adjacent
/// to the executable, allowing TLS JA4 & HTTP/2 fingerprints to stay synchronized with UA/Client Hints.
pub fn detect_chromium_version(exe_path: &Path) -> Option<(u32, String)> {
    let parent = exe_path.parent()?;
    let mut best: Option<(u32, u32, u32, u32)> = None;

    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str() {
                if let Some(ver) = parse_four_part_version(name) {
                    if best.is_none_or(|cur| ver > cur) {
                        best = Some(ver);
                    }
                }
            }
        }
    }

    let (maj, min, bld, pat) = best?;
    let exe_name = exe_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Chrome uses minor == 0 (e.g. 159.0.8154.59); Brave encodes its own release in minor/build,
    // so only expose the full 4-part Chromium build for Chrome itself.
    let full = if exe_name.starts_with("chrome") && min == 0 {
        format!("{}.{}.{}.{}", maj, min, bld, pat)
    } else {
        format!("{}.0.0.0", maj)
    };
    Some((maj, full))
}

fn replace_ua_token_version(ua: &str, token: &str, replacement_ver: &str) -> String {
    let Some(idx) = ua.find(token) else {
        return ua.to_string();
    };
    let ver_start = idx + token.len();
    let tail = &ua[ver_start..];
    let ver_len = tail
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(tail.len());
    if ver_len == 0 {
        return ua.to_string();
    }
    let mut out = String::with_capacity(ua.len() + 8);
    out.push_str(&ua[..ver_start]);
    out.push_str(replacement_ver);
    out.push_str(&tail[ver_len..]);
    out
}

/// Aligns fingerprint UA/version fields with the real browser binary so TLS ClientHello (JA4),
/// HTTP/2 SETTINGS, User-Agent, and Sec-CH-UA headers match seamlessly at launch time.
pub fn sync_fingerprint_with_executable(fp: &FingerprintConfig, exe_path: &Path) -> FingerprintConfig {
    let mut out = fp.clone();

    // Sanitize synthetic OS tokens that real Chrome never emits (Chrome freezes Windows at NT 10.0
    // and macOS at Intel Mac OS X 10_15_7).
    out.user_agent = out
        .user_agent
        .replace("Windows NT 11.0", "Windows NT 10.0")
        .replace("Apple Mac OS X 14_7_2", "Intel Mac OS X 10_15_7");

    if let Some((bin_major, bin_full)) = detect_chromium_version(exe_path) {
        let reduced_ver = format!("{}.0.0.0", bin_major);
        out.user_agent = replace_ua_token_version(&out.user_agent, "Chrome/", &reduced_ver);
        out.user_agent = replace_ua_token_version(&out.user_agent, "Edg/", &reduced_ver);
        out.browser_version = bin_full;
    }

    out
}

pub fn extract_proxy_host(proxy_str: &str) -> Option<&str> {
    let clean = proxy_str
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_start_matches("socks5://")
        .trim_start_matches("socks5h://")
        .trim_start_matches("socks4://");

    let host_port = if let Some(at_pos) = clean.rfind('@') {
        &clean[at_pos + 1..]
    } else {
        clean
    };

    let host = if let Some(colon_pos) = host_port.find(':') {
        &host_port[..colon_pos]
    } else {
        host_port
    };

    let trimmed = host.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub async fn create_proxy_auth_extension(
    profile_dir: &Path,
    username: &str,
    password: &str,
) -> Result<PathBuf, String> {
    let ext_dir = profile_dir.join("proxy_auth_ext");
    tokio::fs::create_dir_all(&ext_dir)
        .await
        .map_err(|e| format!("Failed to create proxy auth extension directory: {}", e))?;

    let manifest_json = r#"{
  "version": "1.0.1",
  "manifest_version": 3,
  "name": "Aether Proxy Auto-Auth",
  "permissions": [
    "webRequest",
    "webRequestAuthProvider"
  ],
  "host_permissions": [
    "<all_urls>"
  ],
  "background": {
    "service_worker": "background.js"
  }
}"#;

    let user_escaped = serde_json::to_string(username).unwrap_or_else(|_| format!("\"{}\"", username));
    let pass_escaped = serde_json::to_string(password).unwrap_or_else(|_| format!("\"{}\"", password));

    let background_js = format!(
        r#"var retryCount = {{}};

chrome.webRequest.onAuthRequired.addListener(
  function(details) {{
    if (details.isProxy) {{
      var reqId = details.requestId;
      retryCount[reqId] = (retryCount[reqId] || 0) + 1;
      if (retryCount[reqId] > 3) {{
        delete retryCount[reqId];
        return {{ cancel: true }};
      }}
      return {{
        authCredentials: {{
          username: {},
          password: {}
        }}
      }};
    }}
    return {{}};
  }},
  {{ urls: ["<all_urls>"] }},
  ["blocking"]
);"#,
        user_escaped, pass_escaped
    );

    tokio::fs::write(ext_dir.join("manifest.json"), manifest_json)
        .await
        .map_err(|e| format!("Failed to write manifest.json: {}", e))?;

    tokio::fs::write(ext_dir.join("background.js"), background_js)
        .await
        .map_err(|e| format!("Failed to write background.js: {}", e))?;

    Ok(ext_dir)
}

pub async fn create_shield_extension(
    profile_dir: &Path,
    auth: Option<(&str, &str)>,
    _disable_webrtc: bool,
) -> Result<PathBuf, String> {
    if let Some((user, pass)) = auth {
        create_proxy_auth_extension(profile_dir, user, pass).await
    } else {
        Err("No auth credentials provided".to_string())
    }
}

pub fn build_cli_arguments(
    user_data_dir: &Path,
    port: u16,
    fp: &FingerprintConfig,
    proxy_arg: Option<&str>,
    ext_dirs: &[PathBuf],
    start_url: Option<&str>,
) -> Vec<String> {
    let lang_tag = primary_locale(&fp.language);

    let win_w = fp.screen_width.saturating_sub(48).max(800);
    let win_h = fp.screen_height.saturating_sub(80).max(600);

    let mut args = vec![
        format!("--user-data-dir={}", user_data_dir.to_string_lossy()),
        format!("--remote-debugging-port={}", port),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-blink-features=AutomationControlled".to_string(),
        format!("--user-agent={}", fp.user_agent),
        format!("--window-size={},{}", win_w, win_h),
        "--window-position=16,16".to_string(),
        format!("--time-zone-for-testing={}", fp.timezone),
        format!("--lang={}", lang_tag),
        "--disable-infobars".to_string(),
        "--password-store=basic".to_string(),

        // --- SPEED & PROXY STABILITY FLAGS ---
        // 1. Disable QUIC / HTTP3 (UDP bypass protection & TCP proxy reliability)
        "--disable-quic".to_string(),

        // 2. Disable proactive DNS prefetching & background Google telemetry
        "--dns-prefetch-disable".to_string(),
        "--disable-background-networking".to_string(),

        // 3. DNS-over-HTTPS disabled (prevents DoH bypassing system/profile proxy)
        "--dns-over-https-mode=off".to_string(),

        // 4. Bypass proxy only for loopback addresses (CDP / local bridge)
        "--proxy-bypass-list=127.0.0.1;localhost;::1".to_string(),

        // 5. Disk caching enabled
        "--disk-cache-size=209715200".to_string(),
        "--media-cache-size=104857600".to_string(),

        // 6. Suppress background apps/extensions after closing last window, plus telemetry
        "--disable-background-mode".to_string(),
        "--no-pings".to_string(),
        "--disable-domain-reliability".to_string(),
        "--disable-sync".to_string(),
        "--disable-client-side-phishing-detection".to_string(),
        "--disable-component-update".to_string(),
        "--disable-breakpad".to_string(),
        "--disable-features=Translate,OptimizationHints,MediaRouter,DialMediaRouteProvider,BraveRewards,DnsOverHttps,PreloadMediaEngagementData,BraveNews,BraveVPN,BraveWallet".to_string(),
    ];

    if (fp.device_pixel_ratio - 1.0).abs() > 0.01 && fp.device_pixel_ratio > 0.0 {
        args.push(format!("--force-device-scale-factor={}", fp.device_pixel_ratio));
    }

    // WebRTC handling: never allow public interface exposure when behind a proxy!
    let effective_webrtc = if proxy_arg.is_some() && fp.webrtc_policy == WebRtcPolicy::Default {
        &WebRtcPolicy::DisableNonProxiedUdp
    } else {
        &fp.webrtc_policy
    };

    match effective_webrtc {
        WebRtcPolicy::DisableNonProxiedUdp | WebRtcPolicy::Disabled => {
            args.push("--enforce-webrtc-ip-permission-check".to_string());
            args.push("--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string());
            args.push("--webrtc-ip-handling-policy=disable_non_proxied_udp".to_string());
        }
        WebRtcPolicy::Default => {
            args.push("--webrtc-ip-handling-policy=default_public_interface_only".to_string());
        }
    }

    // Proxy configuration + strict local DNS leak blocker
    if let Some(proxy_str) = proxy_arg {
        args.push(format!("--proxy-server={}", proxy_str));
        if let Some(proxy_host) = extract_proxy_host(proxy_str) {
            args.push(format!(
                "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE {} , EXCLUDE 127.0.0.1 , EXCLUDE localhost",
                proxy_host
            ));
        } else {
            args.push("--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1 , EXCLUDE localhost".to_string());
        }
    }

    // Load Aether Shield Extension (MV3) and optional HTTPS proxy auth extension
    if !ext_dirs.is_empty() {
        let joined = ext_dirs
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(",");
        args.push(format!("--load-extension={}", joined));
    }

    // Startup URL (Aether Guardian IP & Fraud Analytics start page or about:blank)
    args.push("--new-window".to_string());
    args.push(start_url.unwrap_or("about:blank").to_string());

    args
}
