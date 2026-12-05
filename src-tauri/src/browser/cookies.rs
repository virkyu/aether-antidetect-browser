use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub secure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    #[serde(default)]
    pub session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CookieSnapshotResponse {
    pub cookies: Vec<BrowserCookie>,
    pub is_running: bool,
    pub from_cache: bool,
    pub has_pending: bool,
    pub pending_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CookieImportResult {
    pub imported: usize,
    pub skipped: usize,
    pub detected_format: String,
    pub queued: bool,
    pub cookies: Vec<BrowserCookie>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CookieExportResult {
    pub json: String,
    pub netscape: String,
    pub count: usize,
    pub from_cache: bool,
}

pub fn profile_data_root(profile_id: &str) -> PathBuf {
    let mut dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    dir.push(".aether");
    dir.push("profiles");
    dir.push(profile_id);
    dir
}

pub fn normalize_same_site(raw: Option<&str>) -> Option<String> {
    let val = raw?.trim().to_ascii_lowercase();
    match val.as_str() {
        "lax" => Some("Lax".to_string()),
        "strict" => Some("Strict".to_string()),
        "none" | "no_restriction" => Some("None".to_string()),
        _ => None,
    }
}

fn extract_domain_from_url(url_str: &str) -> Option<String> {
    let without_scheme = url_str
        .trim()
        .strip_prefix("https://")
        .or_else(|| url_str.trim().strip_prefix("http://"))?;
    let host_port = without_scheme.split('/').next()?;
    let host = host_port.split(':').next()?.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

pub fn cookies_from_cdp_response(val: &Value) -> Vec<BrowserCookie> {
    let Some(arr) = val.get("cookies").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| parse_single_json_cookie(item))
        .collect()
}

fn parse_single_json_cookie(item: &Value) -> Option<BrowserCookie> {
    let name = item.get("name")?.as_str()?.to_string();
    if name.trim().is_empty() {
        return None;
    }
    let value = item
        .get("value")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let domain = item
        .get("domain")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            item.get("url")
                .and_then(|v| v.as_str())
                .and_then(extract_domain_from_url)
        })?;

    let path = item
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("/")
        .to_string();

    let raw_exp = item
        .get("expires")
        .or_else(|| item.get("expirationDate"))
        .and_then(|v| v.as_f64());

    let explicit_session = item
        .get("session")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let expires = match raw_exp {
        Some(e) if !explicit_session && e > 0.0 && e.is_finite() => Some(e),
        _ => None,
    };

    let http_only = item
        .get("httpOnly")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let same_site = normalize_same_site(item.get("sameSite").and_then(|v| v.as_str()));
    let mut secure = item
        .get("secure")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if same_site.as_deref() == Some("None") || name.starts_with("__Host-") || name.starts_with("__Secure-") {
        secure = true;
    }

    let host_only = item.get("hostOnly").and_then(|v| v.as_bool());

    Some(BrowserCookie {
        name,
        value,
        domain,
        path,
        expires,
        http_only,
        secure,
        same_site,
        session: expires.is_none(),
        host_only,
    })
}

pub fn parse_cookies_input(raw: &str) -> Result<(String, Vec<BrowserCookie>, usize), String> {
    let cleaned = raw.trim().trim_start_matches('\u{feff}');
    if cleaned.is_empty() {
        return Err("Brak danych wejściowych do zaimportowania".to_string());
    }

    if cleaned.starts_with('[') || cleaned.starts_with('{') {
        let parsed: Value = serde_json::from_str(cleaned)
            .map_err(|e| format!("Nieprawidłowy JSON ciasteczek: {}", e))?;
        let arr = if let Some(a) = parsed.as_array() {
            a
        } else if let Some(a) = parsed.get("cookies").and_then(|v| v.as_array()) {
            a
        } else {
            return Err("JSON musi być tablicą ciasteczek lub obiektem z polem \"cookies\"".to_string());
        };

        let mut cookies = Vec::with_capacity(arr.len());
        let mut skipped = 0usize;
        for item in arr {
            match parse_single_json_cookie(item) {
                Some(c) => cookies.push(c),
                None => skipped += 1,
            }
        }
        if cookies.is_empty() {
            return Err("Nie znaleziono żadnych poprawnych ciasteczek w JSON".to_string());
        }
        return Ok(("json".to_string(), cookies, skipped));
    }

    // Parse Netscape HTTP Cookie File format
    let mut cookies = Vec::new();
    let mut skipped = 0usize;
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (http_only, effective) = if let Some(rest) = trimmed.strip_prefix("#HttpOnly_") {
            (true, rest)
        } else if trimmed.starts_with('#') {
            continue;
        } else {
            (false, trimmed)
        };

        let parts: Vec<&str> = effective.splitn(7, '\t').collect();
        if parts.len() < 7 {
            skipped += 1;
            continue;
        }

        let domain = parts[0].trim();
        let include_subdomains = parts[1].trim().eq_ignore_ascii_case("true");
        let path = if parts[2].trim().is_empty() {
            "/"
        } else {
            parts[2].trim()
        };
        let mut secure = parts[3].trim().eq_ignore_ascii_case("true");
        let exp_num = parts[4].trim().parse::<i64>().unwrap_or(0);
        let name = parts[5].trim();
        let value = parts[6];

        if domain.is_empty() || name.is_empty() {
            skipped += 1;
            continue;
        }
        if name.starts_with("__Host-") || name.starts_with("__Secure-") {
            secure = true;
        }
        let expires = if exp_num > 0 {
            Some(exp_num as f64)
        } else {
            None
        };

        cookies.push(BrowserCookie {
            name: name.to_string(),
            value: value.to_string(),
            domain: domain.to_string(),
            path: path.to_string(),
            expires,
            http_only,
            secure,
            same_site: None,
            session: expires.is_none(),
            host_only: Some(!include_subdomains),
        });
    }

    if cookies.is_empty() {
        return Err("Nie rozpoznano formatu JSON ani Netscape (.txt) — sprawdź dane wejściowe".to_string());
    }

    Ok(("netscape".to_string(), cookies, skipped))
}

/// Convert into a clean Chromium CDP `Network.CookieParam` JSON payload.
pub fn to_cdp_cookie_param(c: &BrowserCookie) -> Value {
    let clean_host = c.domain.trim().trim_start_matches('.');
    let path = if c.path.starts_with('/') {
        c.path.as_str()
    } else {
        "/"
    };
    let is_host_prefix = c.name.starts_with("__Host-");
    let secure = c.secure
        || is_host_prefix
        || c.name.starts_with("__Secure-")
        || c.same_site.as_deref() == Some("None");
    let scheme = if secure { "https" } else { "http" };
    let is_host_only = is_host_prefix
        || match c.host_only {
            Some(v) => v,
            None => !c.domain.trim().starts_with('.'),
        };

    let mut obj = serde_json::Map::new();
    obj.insert("name".to_string(), json!(c.name));
    obj.insert("value".to_string(), json!(c.value));
    obj.insert("path".to_string(), json!(if is_host_prefix { "/" } else { path }));
    obj.insert("httpOnly".to_string(), json!(c.http_only));
    obj.insert("secure".to_string(), json!(secure));

    if is_host_only {
        obj.insert(
            "url".to_string(),
            json!(format!(
                "{}://{}{}",
                scheme,
                clean_host,
                if is_host_prefix { "/" } else { path }
            )),
        );
    } else {
        let domain_val = if c.domain.trim().starts_with('.') {
            c.domain.trim().to_string()
        } else {
            format!(".{}", clean_host)
        };
        obj.insert("domain".to_string(), json!(domain_val));
        obj.insert(
            "url".to_string(),
            json!(format!("{}://{}{}", scheme, clean_host, path)),
        );
    }

    if let Some(exp) = c.expires {
        if exp > 0.0 && exp.is_finite() {
            obj.insert("expires".to_string(), json!(exp));
        }
    }
    if let Some(ref ss) = c.same_site {
        obj.insert("sameSite".to_string(), json!(ss));
    }

    Value::Object(obj)
}

pub fn export_cookies_to_netscape(cookies: &[BrowserCookie]) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n# Exported by Aether Browser\n\n");
    for c in cookies {
        let domain_trimmed = c.domain.trim();
        let is_domain_cookie = match c.host_only {
            Some(ho) => !ho,
            None => domain_trimmed.starts_with('.'),
        };
        let domain_col = if is_domain_cookie && !domain_trimmed.starts_with('.') {
            format!(".{}", domain_trimmed)
        } else {
            domain_trimmed.to_string()
        };
        let prefix = if c.http_only { "#HttpOnly_" } else { "" };
        let flag = if is_domain_cookie { "TRUE" } else { "FALSE" };
        let secure_flag = if c.secure { "TRUE" } else { "FALSE" };
        let exp = c.expires.map(|e| e.floor() as i64).filter(|&e| e > 0).unwrap_or(0);
        let path = if c.path.is_empty() { "/" } else { c.path.as_str() };
        out.push_str(&format!(
            "{}{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            prefix, domain_col, flag, path, secure_flag, exp, c.name, c.value
        ));
    }
    out
}

async fn read_cookie_file(path: &Path) -> Option<Vec<BrowserCookie>> {
    let raw = tokio::fs::read_to_string(path).await.ok()?;
    serde_json::from_str::<Vec<BrowserCookie>>(&raw).ok()
}

async fn write_cookie_file(path: &Path, cookies: &[BrowserCookie]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    let data = serde_json::to_string_pretty(cookies).map_err(|e| e.to_string())?;
    tokio::fs::write(path, data)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn save_pending_cookies(profile_dir: &Path, cookies: &[BrowserCookie]) -> Result<(), String> {
    write_cookie_file(&profile_dir.join("pending_cookies.json"), cookies).await
}

pub async fn read_pending_cookies(profile_dir: &Path) -> Vec<BrowserCookie> {
    read_cookie_file(&profile_dir.join("pending_cookies.json"))
        .await
        .unwrap_or_default()
}

pub async fn take_pending_cookies(profile_dir: &Path) -> Vec<BrowserCookie> {
    let path = profile_dir.join("pending_cookies.json");
    let list = read_cookie_file(&path).await.unwrap_or_default();
    if path.exists() {
        let _ = tokio::fs::remove_file(&path).await;
    }
    list
}

pub async fn save_cookie_snapshot(profile_dir: &Path, cookies: &[BrowserCookie]) -> Result<(), String> {
    write_cookie_file(&profile_dir.join("cookies_snapshot.json"), cookies).await
}

pub async fn read_cookie_snapshot(profile_dir: &Path) -> Option<Vec<BrowserCookie>> {
    read_cookie_file(&profile_dir.join("cookies_snapshot.json")).await
}

pub async fn clear_cookie_files(profile_dir: &Path) {
    let pending = profile_dir.join("pending_cookies.json");
    let snapshot = profile_dir.join("cookies_snapshot.json");
    if pending.exists() {
        let _ = tokio::fs::remove_file(&pending).await;
    }
    if snapshot.exists() {
        let _ = tokio::fs::remove_file(&snapshot).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_json_cookies_and_cdp_normalization() {
        let raw = r#"[
          {
            "name": "__Host-session",
            "value": "abc123",
            "domain": "app.example.com",
            "path": "/",
            "httpOnly": true,
            "secure": false,
            "hostOnly": true,
            "sameSite": "lax",
            "expirationDate": 1893456000.5
          },
          {
            "name": "cf_clearance",
            "value": "xyz",
            "domain": ".example.com",
            "path": "/",
            "sameSite": "no_restriction",
            "session": true
          }
        ]"#;

        let (fmt, cookies, skipped) = parse_cookies_input(raw).unwrap();
        assert_eq!(fmt, "json");
        assert_eq!(skipped, 0);
        assert_eq!(cookies.len(), 2);

        let host_cdp = to_cdp_cookie_param(&cookies[0]);
        assert!(host_cdp.get("domain").is_none(), "__Host- cookie must omit domain");
        assert_eq!(host_cdp["url"], "https://app.example.com/");
        assert_eq!(host_cdp["secure"], true);
        assert_eq!(host_cdp["sameSite"], "Lax");

        let domain_cdp = to_cdp_cookie_param(&cookies[1]);
        assert_eq!(domain_cdp["domain"], ".example.com");
        assert_eq!(domain_cdp["sameSite"], "None");
        assert_eq!(domain_cdp["secure"], true);
        assert!(domain_cdp.get("expires").is_none());
    }

    #[test]
    fn test_netscape_roundtrip_with_httponly() {
        let netscape = "\
# Netscape HTTP Cookie File
#HttpOnly_.github.com\tTRUE\t/\tTRUE\t1893456000\tuser_session\tsecret=val
api.test.pl\tFALSE\t/v1\tFALSE\t0\tsid\t9912
";
        let (fmt, parsed, skipped) = parse_cookies_input(netscape).unwrap();
        assert_eq!(fmt, "netscape");
        assert_eq!(skipped, 0);
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].http_only);
        assert_eq!(parsed[0].domain, ".github.com");
        assert_eq!(parsed[0].host_only, Some(false));
        assert!(!parsed[1].http_only);
        assert_eq!(parsed[1].host_only, Some(true));
        assert!(parsed[1].session);

        let exported = export_cookies_to_netscape(&parsed);
        assert!(exported.contains("#HttpOnly_.github.com\tTRUE\t/\tTRUE\t1893456000\tuser_session\tsecret=val"));
        assert!(exported.contains("api.test.pl\tFALSE\t/v1\tFALSE\t0\tsid\t9912"));
    }
}
