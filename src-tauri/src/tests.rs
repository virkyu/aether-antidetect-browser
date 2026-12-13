#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use crate::browser::guardian::compute_fraud_analytics;
    use crate::browser::shield::{
        build_user_agent_metadata_value, clamp_device_memory_gb, deterministic_webgl_profile,
        generate_spoof_js, primary_locale,
    };
    use crate::browser::{
        build_cli_arguments, detect_chromium_executable, sync_fingerprint_with_executable,
        ProcessManager,
    };
    use crate::models::{FingerprintConfig, OsType, WebRtcPolicy};

    #[test]
    fn test_fingerprint_default_consistency() {
        let fp = FingerprintConfig::default();
        assert_eq!(fp.screen_width, 1920);
        assert_eq!(fp.screen_height, 1080);
        assert_eq!(fp.hardware_concurrency, 8);
        assert_eq!(fp.device_memory_gb, 8);
        assert!(fp.user_agent.contains("Chrome"));
    }

    #[test]
    fn test_cli_arguments_generation_and_leak_prevention() {
        let user_data = PathBuf::from("C:\\Users\\Test\\.aether\\profiles\\p1\\data");
        let mut fp = FingerprintConfig::default();
        fp.language = "pl-PL,pl;q=0.9,en-US;q=0.8".to_string();
        fp.webrtc_policy = WebRtcPolicy::Default;
        let port = 9333;
        let proxy_str = "http://127.0.0.1:41234";
        let start_url = "http://127.0.0.1:50000/start?profileId=p1";

        let args = build_cli_arguments(&user_data, port, &fp, Some(proxy_str), &[], Some(start_url));

        assert!(args.iter().any(|a| a.starts_with("--user-data-dir=")));
        assert!(args.iter().any(|a| a == "--remote-debugging-port=9333"));
        assert!(args.iter().any(|a| a == "--disable-blink-features=AutomationControlled"));
        assert!(args.iter().any(|a| a == "--disable-background-mode"));
        assert!(args.iter().any(|a| a == "--lang=pl-PL"));
        assert!(args.iter().any(|a| a == "--disable-background-networking"));
        assert!(args.iter().any(|a| a.starts_with("--host-resolver-rules=MAP * ~NOTFOUND")));
        assert!(args.iter().any(|a| a == "--proxy-server=http://127.0.0.1:41234"));
        assert!(args.iter().any(|a| a.contains("webrtc-ip-handling-policy=disable_non_proxied_udp")));
        assert!(!args.iter().any(|a| a == "--disable-webrtc"));
        assert!(!args.iter().any(|a| a == "--remote-allow-origins=*"));
        assert!(!args.iter().any(|a| a == "--test-type"));
        assert_eq!(args.last().unwrap(), start_url);
    }

    #[test]
    fn test_shield_js_deterministic_and_os_matched() {
        assert_eq!(primary_locale("pl-PL,pl;q=0.9,en-US;q=0.8"), "pl-PL");
        let (vendor, renderer) = deterministic_webgl_profile(&OsType::Macos, 0);
        assert!(vendor.contains("Apple") || vendor.contains("Intel"));
        assert!(!renderer.contains("NVIDIA"));

        let fp = FingerprintConfig::default();
        let js_a1 = generate_spoof_js("profile-123", &fp, true);
        let js_a2 = generate_spoof_js("profile-123", &fp, true);
        let js_b = generate_spoof_js("profile-999", &fp, true);
        assert_eq!(js_a1, js_a2);
        assert_ne!(js_a1, js_b);
        assert!(js_a1.contains("\"webrtcMode\":\"scrub_local\""));
    }

    #[test]
    fn test_fraud_analytics_scoring() {
        let (clean_score, clean_risk, pl_ok, tz_ok, _) = compute_fraud_analytics(
            "PL",
            "Europe/Warsaw",
            "Orange Polska",
            "Orange",
            "AS5617",
            false,
            false,
            true,
            true,
            "PL",
            "Europe/Warsaw",
        );
        assert!(pl_ok);
        assert!(tz_ok);
        assert_eq!(clean_risk, "clean");
        assert!(clean_score < 20);

        let (high_score, high_risk, match_ok, _, _) = compute_fraud_analytics(
            "DE",
            "Europe/Berlin",
            "Hetzner Online GmbH",
            "Hetzner",
            "AS24940",
            true,
            true,
            false,
            true,
            "PL",
            "Europe/Warsaw",
        );
        assert!(!match_ok);
        assert_eq!(high_risk, "high");
        assert!(high_score >= 60);
    }

    #[test]
    fn test_find_free_port() {
        let port = ProcessManager::find_free_port().expect("Must allocate free OS port");
        assert!(port > 1024);
    }

    #[test]
    fn test_detect_chromium_executable() {
        let detected = detect_chromium_executable(None);
        assert!(detected.is_some(), "At least one Chromium browser (Edge/Chrome/Brave) must be detected on this Windows host");
        let path = detected.unwrap();
        assert!(path.exists());
    }

    #[test]
    fn test_proxy_bulk_import_parsing() {
        let input = "127.0.0.1:8080\n192.168.1.50:9050:admin:secret123\nsocks5://proxyuser:pass@10.0.0.1:1080";
        let lines: Vec<&str> = input.lines().collect();
        assert_eq!(lines.len(), 3);
    }

    #[tokio::test]
    async fn test_guardian_ip_history_persistence_dedup_and_clear() {
        use crate::browser::guardian::{
            clear_ip_history_in_db, load_ip_history_from_db, record_ip_history_entry, IpCheckReport,
        };
        use sqlx::SqlitePool;

        let pool = SqlitePool::connect("sqlite::memory:")
            .await
            .expect("Failed to open in-memory SQLite");

        let make_report = |ip: &str, cc: &str, proxy_title: &str, score: i32, ts: &str| IpCheckReport {
            ip: ip.to_string(),
            country_code: cc.to_string(),
            country_name: if cc == "PL" { "Poland".to_string() } else { "Germany".to_string() },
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
            fraud_score: score,
            risk_level: if score >= 55 { "high".to_string() } else { "clean".to_string() },
            scamalytics_score: Some(score),
            scamalytics: None,
            expected_country: "PL".to_string(),
            country_matches_expected: cc == "PL",
            profile_timezone: "Europe/Warsaw".to_string(),
            timezone_matches_profile: true,
            proxy_used: true,
            proxy_id: Some("px-1".to_string()),
            proxy_title: proxy_title.to_string(),
            has_rotation_url: true,
            checked_at: ts.to_string(),
            factors: vec![],
            error: None,
        };

        // 1. Initial check on prof-1
        let r1 = make_report("83.22.14.101", "PL", "PL Proxy 1", 5, "2026-12-01T10:00:00Z");
        record_ip_history_entry(&pool, "prof-1", "Konto #1", &r1, "check")
            .await
            .unwrap();

        // 2. Repeated check with same IP + proxy on prof-1 should deduplicate (update timestamp)
        let r1_dup = make_report("83.22.14.101", "PL", "PL Proxy 1", 8, "2026-12-01T10:01:00Z");
        record_ip_history_entry(&pool, "prof-1", "Konto #1", &r1_dup, "check")
            .await
            .unwrap();

        let hist_p1 = load_ip_history_from_db(&pool, Some("prof-1"), 20)
            .await
            .unwrap();
        assert_eq!(hist_p1.len(), 1);
        assert_eq!(hist_p1[0].fraud_score, 8);
        assert_eq!(hist_p1[0].seen_count, 1);

        // 3. Rotation to a new IP on prof-1 creates a second row
        let r2 = make_report("185.199.108.42", "DE", "PL Proxy 1", 65, "2026-12-01T10:02:00Z");
        record_ip_history_entry(&pool, "prof-1", "Konto #1", &r2, "refresh")
            .await
            .unwrap();

        // 4. Same old IP used on prof-2 inserts separate profile entry & increments seen_count
        let r3 = make_report("83.22.14.101", "PL", "PL Proxy 1", 5, "2026-12-01T10:03:00Z");
        record_ip_history_entry(&pool, "prof-2", "Konto #2", &r3, "check")
            .await
            .unwrap();

        // 5. Failed check must not be stored
        let mut r_err = make_report("Offline / Timeout", "??", "PL Proxy 1", 70, "2026-12-01T10:04:00Z");
        r_err.error = Some("Timeout".to_string());
        record_ip_history_entry(&pool, "prof-2", "Konto #2", &r_err, "check")
            .await
            .unwrap();

        let all = load_ip_history_from_db(&pool, None, 20).await.unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].ip, "83.22.14.101");
        assert_eq!(all[0].profile_id, "prof-2");
        assert_eq!(all[0].seen_count, 2);
        assert_eq!(all[0].scamalytics_score, Some(5));
        assert_eq!(all[1].ip, "185.199.108.42");
        assert_eq!(all[1].source, "refresh");
        assert_eq!(all[1].scamalytics_score, Some(65));

        // 6. Clear single profile keeps prof-1 intact
        clear_ip_history_in_db(&pool, Some("prof-2")).await.unwrap();
        let remaining = load_ip_history_from_db(&pool, None, 20).await.unwrap();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|e| e.profile_id == "prof-1"));
    }

    #[test]
    fn test_scamalytics_html_parser_clean_and_high_risk() {
        use crate::browser::guardian::parse_scamalytics_html;

        let clean_html = r#"
        <html><body>
          <div class="panel_title high_risk" style="background-color: #009a60">Low Risk</div>
          <div class="score_bar"><div class="score">Fraud Score: 4</div></div>
          <div class="panel_body">We consider <b>web traffic</b> from <b>8.8.8.8</b> to present a low fraud risk.</div>
          <pre>"ip":"8.8.8.8", "score":"4", "risk":"low", "is_blacklisted_external": false</pre>
          <table>
            <tr><th>Datacenter</th><td>Yes</td></tr>
            <tr><th>Firehol</th><td>No</td></tr>
            <tr><th>Anonymizing VPN</th><td>No</td></tr>
            <tr><th>Tor Exit Node</th><td>No</td></tr>
            <tr><th>Server</th><td>Yes</td></tr>
            <tr><th>Public Proxy</th><td>No</td></tr>
            <tr><th>Web Proxy</th><td>No</td></tr>
            <tr><th>Residential Proxy</th><td>No</td></tr>
          </table>
        </body></html>
        "#;

        let clean = parse_scamalytics_html("8.8.8.8", clean_html).expect("Should parse clean IP HTML");
        assert_eq!(clean.score, Some(4));
        assert_eq!(clean.risk, "Low Risk");
        assert_eq!(clean.url, "https://scamalytics.com/ip/8.8.8.8");
        assert_eq!(clean.is_blacklisted_external, Some(false));
        assert_eq!(clean.datacenter, Some(true));
        assert_eq!(clean.anonymizing_vpn, Some(false));
        assert_eq!(clean.server, Some(true));
        assert!(clean.blacklists.is_empty());
        assert!(clean.fetched_ok);

        let risky_html = r#"
        <html><body>
          <div class="panel_title high_risk">Very High Risk</div>
          <div class="score">Fraud Score: 89</div>
          <pre>"ip":"185.220.101.4", "score":"89", "risk":"very high", "is_blacklisted_external": true</pre>
          <table>
            <tr><th>Firehol</th><td><span class="risk">Yes</span></td></tr>
            <tr><th>Spamhaus</th><td>Yes</td></tr>
            <tr><th>Anonymizing VPN</th><td>Yes</td></tr>
            <tr><th>Tor Exit Node</th><td>Yes</td></tr>
            <tr><th>Residential Proxy</th><td>No</td></tr>
            <tr><th>Public Proxy</th><td>Yes</td></tr>
          </table>
        </body></html>
        "#;

        let risky = parse_scamalytics_html("185.220.101.4", risky_html).expect("Should parse risky IP HTML");
        assert_eq!(risky.score, Some(89));
        assert_eq!(risky.risk, "Very High Risk");
        assert_eq!(risky.is_blacklisted_external, Some(true));
        assert_eq!(risky.anonymizing_vpn, Some(true));
        assert_eq!(risky.tor_exit_node, Some(true));
        assert_eq!(risky.public_proxy, Some(true));
        assert_eq!(risky.residential_proxy, Some(false));
        assert_eq!(risky.blacklists, vec!["Firehol".to_string(), "Spamhaus".to_string()]);
    }

    #[tokio::test]
    async fn test_activity_logs_persistence_and_clear() {
        use crate::database::{clear_activity_logs_db, load_activity_logs, record_activity_log};
        use sqlx::SqlitePool;

        let pool = SqlitePool::connect("sqlite::memory:")
            .await
            .expect("Failed to open in-memory SQLite");

        record_activity_log(
            &pool,
            "Profile Created",
            "profile",
            Some("p1"),
            Some("Konto Alpha"),
            Some("Chrome / Windows"),
            "success",
        )
        .await
        .unwrap();

        record_activity_log(
            &pool,
            "Proxy Checked",
            "proxy",
            Some("px1"),
            Some("PL Mobile"),
            Some("Timeout"),
            "error",
        )
        .await
        .unwrap();

        let logs = load_activity_logs(&pool, 50).await.unwrap();
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].action, "Proxy Checked");
        assert_eq!(logs[0].status, "error");
        assert_eq!(logs[1].action, "Profile Created");

        clear_activity_logs_db(&pool).await.unwrap();
        let after = load_activity_logs(&pool, 50).await.unwrap();
        assert!(after.is_empty());
    }

    #[tokio::test]
    async fn test_stale_running_profile_self_heals_when_browser_closed() {
        use crate::browser::ProcessManager;
        use crate::models::{CreateProfileInput, ProfileStatus};
        use crate::services::ProfileService;
        use sqlx::SqlitePool;

        let pool = SqlitePool::connect("sqlite::memory:")
            .await
            .expect("Failed to open in-memory SQLite");

        sqlx::query(
            r#"
            CREATE TABLE profiles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                group_id TEXT,
                group_name TEXT,
                tags TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL DEFAULT 'idle',
                fingerprint TEXT NOT NULL,
                proxy_id TEXT,
                proxy_summary TEXT,
                notes TEXT,
                is_favorite INTEGER NOT NULL DEFAULT 0,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                pid INTEGER,
                debugging_port INTEGER,
                last_launched_at TEXT,
                total_runtime_sec INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE activity_logs (
                id TEXT PRIMARY KEY,
                timestamp TEXT NOT NULL,
                action TEXT NOT NULL,
                entity_type TEXT NOT NULL,
                entity_id TEXT,
                entity_name TEXT,
                details TEXT,
                status TEXT NOT NULL
            );
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        let svc = ProfileService::new(pool.clone(), ProcessManager::new(None));
        let created = svc
            .create_profile(CreateProfileInput {
                name: "Close Test".to_string(),
                group_id: None,
                group_name: None,
                tags: None,
                fingerprint: None,
                proxy_id: None,
                notes: None,
            })
            .await
            .unwrap();

        // Simulate stale 'running' state left after browser window closed
        sqlx::query("UPDATE profiles SET status = 'running', pid = 999999, debugging_port = 9222 WHERE id = ?")
            .bind(&created.id)
            .execute(&pool)
            .await
            .unwrap();

        let fetched = svc.get_profiles().await.unwrap();
        assert_eq!(fetched.len(), 1);
        assert_eq!(fetched[0].status, ProfileStatus::Idle);
        assert!(fetched[0].pid.is_none());
        assert!(fetched[0].debugging_port.is_none());

        // Also verify cleanup_stale_running_profiles clears any stuck stopping/running rows
        sqlx::query("UPDATE profiles SET status = 'stopping', pid = 888888 WHERE id = ?")
            .bind(&created.id)
            .execute(&pool)
            .await
            .unwrap();
        svc.cleanup_stale_running_profiles().await;
        let fetched_after = svc.get_profiles().await.unwrap();
        assert_eq!(fetched_after[0].status, ProfileStatus::Idle);
        assert!(fetched_after[0].pid.is_none());
    }

    #[test]
    fn test_device_memory_clamping_and_client_hints_alignment() {
        assert_eq!(clamp_device_memory_gb(32), 8.0);
        assert_eq!(clamp_device_memory_gb(16), 8.0);
        assert_eq!(clamp_device_memory_gb(8), 8.0);
        assert_eq!(clamp_device_memory_gb(4), 4.0);
        assert_eq!(clamp_device_memory_gb(0), 0.5);

        let mut fp = FingerprintConfig::default();
        fp.device_memory_gb = 32;
        fp.browser_version = "159.0.8154.59".to_string();

        let meta = build_user_agent_metadata_value(&fp);
        let brands = meta["brands"].as_array().unwrap();
        assert_eq!(brands[0]["brand"], "Not(A:Brand");
        assert_eq!(brands[0]["version"], "99");
        assert_eq!(brands[1]["version"], "159");
        assert_eq!(meta["fullVersionList"][1]["version"], "159.0.8154.59");

        let js = generate_spoof_js("test-stealth-profile", &fp, true);
        assert!(js.contains("\"deviceMemory\":8.0"));
        assert!(!js.contains("\"deviceMemory\":32"));
        assert!(!js.contains("__aetherShieldApplied"));
        assert!(js.contains("OffscreenCanvasRenderingContext2D"));
        assert!(js.contains("\"version\":\"99\""));
        assert!(js.contains("159.0.8154.59"));
    }

    #[test]
    fn test_sync_fingerprint_sanitizes_fake_os_and_matches_installed_version() {
        let base_dir = std::env::temp_dir().join(format!("aether_ver_test_{}", uuid::Uuid::new_v4()));
        let ver_dir = base_dir.join("159.0.8154.59");
        std::fs::create_dir_all(&ver_dir).unwrap();
        let fake_exe = base_dir.join("chrome.exe");
        std::fs::write(&fake_exe, b"MZ").unwrap();

        let mut fp = FingerprintConfig::default();
        fp.user_agent = "Mozilla/5.0 (Windows NT 11.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36".to_string();
        fp.browser_version = "133.0.0.0".to_string();

        let synced = sync_fingerprint_with_executable(&fp, &fake_exe);
        let _ = std::fs::remove_dir_all(&base_dir);

        assert!(!synced.user_agent.contains("Windows NT 11.0"));
        assert!(synced.user_agent.contains("Windows NT 10.0"));
        assert!(synced.user_agent.contains("Chrome/159.0.0.0"));
        assert_eq!(synced.browser_version, "159.0.8154.59");
    }

    #[test]
    fn test_proxy_geo_alignment_updates_timezone_language_and_auto_geolocation() {
        use crate::browser::guardian::{align_fingerprint_to_proxy_geo, ProxyGeoContext};

        let mut fp = FingerprintConfig::default();
        fp.timezone = "Europe/Warsaw".to_string();
        fp.language = "pl-PL,pl;q=0.9,en-US;q=0.8".to_string();

        let geo_de = ProxyGeoContext {
            country_code: "DE".to_string(),
            timezone: "Europe/Berlin".to_string(),
            latitude: Some(52.52),
            longitude: Some(13.405),
        };
        align_fingerprint_to_proxy_geo(&mut fp, &geo_de);

        assert_eq!(fp.timezone, "Europe/Berlin");
        assert!(fp.language.starts_with("de-DE"));
        assert_eq!(fp.geolocation.mode, "manual");
        assert_eq!(fp.geolocation.latitude, Some(52.52));
        assert_eq!(fp.geolocation.longitude, Some(13.405));
    }

    #[test]
    fn test_proxy_bridge_strips_forwarding_headers_on_origin() {
        use crate::browser::proxy_bridge::build_upstream_http_header;

        let raw = "GET http://example.com/test HTTP/1.1\r\nHost: example.com\r\nProxy-Connection: keep-alive\r\nProxy-Authorization: Basic secret\r\nX-Forwarded-For: 1.2.3.4\r\nForwarded: for=1.2.3.4\r\nVia: 1.1 proxy\r\nX-Real-IP: 1.2.3.4\r\n\r\n";
        let rebuilt = String::from_utf8(build_upstream_http_header(raw, None, true, true)).unwrap();

        assert!(rebuilt.starts_with("GET /test HTTP/1.1\r\n"));
        assert!(!rebuilt.contains("X-Forwarded-For"));
        assert!(!rebuilt.contains("Forwarded:"));
        assert!(!rebuilt.contains("Via:"));
        assert!(!rebuilt.contains("X-Real-IP"));
        assert!(!rebuilt.contains("Proxy-Authorization"));
        assert!(!rebuilt.contains("Proxy-Connection"));
        assert!(rebuilt.contains("Connection: close\r\n"));
    }

    #[test]
    fn test_webrtc_prototype_and_webgpu_canvas_stealth() {
        let mut fp = FingerprintConfig::default();
        fp.webgl_noise = true;
        let js = generate_spoof_js("cf-stealth-test", &fp, true);

        // Prototype-level WebRTC scrubbing preserves instance property cleanliness & constructor parity
        assert!(js.contains("const rtcProto = window.RTCPeerConnection.prototype;"));
        assert!(!js.contains("window.RTCPeerConnection = WrappedRTC"));
        // WebGPU aligns vendor/description with spoofed WebGL GPU
        assert!(js.contains("navigator.gpu"));
        // Edge/alpha-safe Canvas noise skips uniform fills & silent Audio buffers
        assert!(js.contains("isSemiAlpha"));
        assert!(js.contains("Math.abs(arr[i]) > 1e-4"));
    }

    #[test]
    fn test_window_geometry_fits_inside_screen_bounds() {
        let fp = FingerprintConfig::default();
        let args = build_cli_arguments(
            &PathBuf::from("C:\\tmp\\prof"),
            9444,
            &fp,
            None,
            &[],
            None,
        );
        let size_arg = args.iter().find(|a| a.starts_with("--window-size=")).unwrap();
        let pos_arg = args.iter().find(|a| a.starts_with("--window-position=")).unwrap();
        let coords: Vec<u32> = size_arg
            .trim_start_matches("--window-size=")
            .split(',')
            .map(|n| n.parse::<u32>().unwrap())
            .collect();
        let pos: Vec<u32> = pos_arg
            .trim_start_matches("--window-position=")
            .split(',')
            .map(|n| n.parse::<u32>().unwrap())
            .collect();
        assert!(pos[0] + coords[0] <= fp.screen_width);
        assert!(pos[1] + coords[1] <= fp.screen_height - 40);
        assert!(!args.iter().any(|a| a.starts_with("--force-device-scale-factor=")));
    }
}
