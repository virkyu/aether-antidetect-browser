use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch, RwLock};

const HEADER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const UPSTREAM_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub enum UpstreamProxyType {
    Http,
    Socks5,
}

#[derive(Debug, Clone)]
pub struct UpstreamProxyConfig {
    pub kind: UpstreamProxyType,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

/// Monotonic tunnel generation counter with event-driven watch notifications
/// so active `copy_bidirectional` tunnels are interrupted only on actual rotation.
#[derive(Debug)]
pub struct ProxyEpoch {
    counter: AtomicU64,
    tx: watch::Sender<u64>,
}

impl ProxyEpoch {
    pub fn new(initial: u64) -> Self {
        let (tx, _rx) = watch::channel(initial);
        Self {
            counter: AtomicU64::new(initial),
            tx,
        }
    }

    pub fn current(&self) -> u64 {
        self.counter.load(Ordering::SeqCst)
    }

    pub fn bump(&self) -> u64 {
        let next = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.tx.send(next);
        next
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.tx.subscribe()
    }
}

pub struct ProxyBridgeHandle {
    pub local_port: u16,
    pub shared_cfg: Arc<RwLock<Option<UpstreamProxyConfig>>>,
    pub epoch: Arc<ProxyEpoch>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl ProxyBridgeHandle {
    pub async fn set_upstream(&self, cfg: Option<UpstreamProxyConfig>) {
        let mut guard = self.shared_cfg.write().await;
        *guard = cfg;
        self.epoch.bump();
    }

    pub fn bump_epoch(&self) {
        self.epoch.bump();
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for ProxyBridgeHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn configure_tcp_stream(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(20))
        .with_interval(Duration::from_secs(5));
    let _ = SockRef::from(stream).set_tcp_keepalive(&keepalive);
}

async fn connect_tcp_with_timeout(
    host: &str,
    port: u16,
    timeout_dur: Duration,
    label: &str,
) -> Result<TcpStream, String> {
    let fut = async {
        if let Ok(ip) = host.parse::<IpAddr>() {
            TcpStream::connect(SocketAddr::new(ip, port)).await
        } else {
            TcpStream::connect((host, port)).await
        }
    };
    let stream = tokio::time::timeout(timeout_dur, fut)
        .await
        .map_err(|_| format!("{} ({}:{}) timed out", label, host, port))?
        .map_err(|e| format!("{} ({}:{}) failed: {}", label, host, port, e))?;
    configure_tcp_stream(&stream);
    Ok(stream)
}

async fn wait_for_epoch_change(mut rx: watch::Receiver<u64>, conn_epoch: u64) {
    loop {
        if *rx.borrow_and_update() != conn_epoch {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub async fn start_proxy_bridge(
    initial_config: Option<UpstreamProxyConfig>,
) -> Result<ProxyBridgeHandle, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to bind local proxy bridge: {}", e))?;
    let local_port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read local proxy bridge port: {}", e))?
        .port();

    let shared_cfg = Arc::new(RwLock::new(initial_config));
    let epoch = Arc::new(ProxyEpoch::new(1));
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    let cfg_clone = Arc::clone(&shared_cfg);
    let epoch_clone = Arc::clone(&epoch);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    tracing::debug!("Shutting down local proxy bridge on port {}", local_port);
                    break;
                }
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, _addr)) => {
                            let cfg_snap = cfg_clone.read().await.clone();
                            let conn_epoch = epoch_clone.current();
                            let epoch_ref = Arc::clone(&epoch_clone);
                            tokio::spawn(async move {
                                if let Err(e) = handle_client_connection(stream, cfg_snap, conn_epoch, epoch_ref).await {
                                    tracing::debug!("Proxy bridge connection closed: {}", e);
                                }
                            });
                        }
                        Err(e) => {
                            tracing::warn!("Proxy bridge accept error on port {}: {}", local_port, e);
                            break;
                        }
                    }
                }
            }
        }
    });

    Ok(ProxyBridgeHandle {
        local_port,
        shared_cfg,
        epoch,
        shutdown_tx: Some(shutdown_tx),
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedHttpRequest {
    pub method: String,
    pub target_host: String,
    pub target_port: u16,
    pub is_connect: bool,
    pub header_end_idx: usize,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| pos + 4)
}

pub fn parse_host_port(raw: &str, default_port: u16) -> Result<(String, u16), String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        if let Some(end_bracket) = trimmed.find(']') {
            let host = trimmed[1..end_bracket].to_string();
            let rest = &trimmed[end_bracket + 1..];
            let port = if let Some(p_str) = rest.strip_prefix(':') {
                p_str.parse::<u16>().unwrap_or(default_port)
            } else {
                default_port
            };
            return Ok((host, port));
        }
    }

    if let Some(colon) = trimmed.rfind(':') {
        let potential_host = &trimmed[..colon];
        let potential_port = &trimmed[colon + 1..];
        if let Ok(port) = potential_port.parse::<u16>() {
            return Ok((potential_host.to_string(), port));
        }
    }

    if trimmed.is_empty() {
        return Err("Empty host".to_string());
    }
    Ok((trimmed.to_string(), default_port))
}

pub fn parse_http_proxy_request(header_bytes: &[u8], header_end: usize) -> Result<ParsedHttpRequest, String> {
    let header_str = std::str::from_utf8(&header_bytes[..header_end])
        .map_err(|_| "Non-UTF8 HTTP request header".to_string())?;
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().ok_or_else(|| "Missing request line".to_string())?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or_else(|| "Missing HTTP method")?.to_uppercase();
    let target = parts.next().ok_or_else(|| "Missing HTTP target")?;

    if method == "CONNECT" {
        let (host, port) = parse_host_port(target, 443)?;
        return Ok(ParsedHttpRequest {
            method,
            target_host: host,
            target_port: port,
            is_connect: true,
            header_end_idx: header_end,
        });
    }

    if let Some(after_scheme) = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))
    {
        let authority = after_scheme.split('/').next().unwrap_or(after_scheme);
        let (host, port) = parse_host_port(authority, 80)?;
        return Ok(ParsedHttpRequest {
            method,
            target_host: host,
            target_port: port,
            is_connect: false,
            header_end_idx: header_end,
        });
    }

    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") {
                let (host, port) = parse_host_port(v, 80)?;
                return Ok(ParsedHttpRequest {
                    method,
                    target_host: host,
                    target_port: port,
                    is_connect: false,
                    header_end_idx: header_end,
                });
            }
        }
    }

    Err("Could not determine target host from proxy request".to_string())
}

fn is_websocket_upgrade(raw_header: &str) -> bool {
    raw_header.split("\r\n").any(|line| {
        if let Some((k, v)) = line.split_once(':') {
            k.trim().eq_ignore_ascii_case("upgrade") && v.trim().eq_ignore_ascii_case("websocket")
        } else {
            false
        }
    })
}

pub fn build_upstream_http_header(
    raw_header: &str,
    auth: Option<(&str, &str)>,
    rewrite_absolute_uri_for_origin: bool,
    force_close: bool,
) -> Vec<u8> {
    let mut lines = raw_header.split("\r\n").collect::<Vec<_>>();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return raw_header.as_bytes().to_vec();
    }

    let mut out = String::with_capacity(raw_header.len() + 128);

    let req_line = lines[0];
    if rewrite_absolute_uri_for_origin {
        let parts: Vec<&str> = req_line.splitn(3, ' ').collect();
        if parts.len() == 3 {
            let method = parts[0];
            let target = parts[1];
            let version = parts[2];
            let origin_path = if let Some(after_scheme) = target
                .strip_prefix("http://")
                .or_else(|| target.strip_prefix("HTTP://"))
            {
                if let Some(slash_idx) = after_scheme.find('/') {
                    &after_scheme[slash_idx..]
                } else {
                    "/"
                }
            } else {
                target
            };
            out.push_str(&format!("{} {} {}\r\n", method, origin_path, version));
        } else {
            out.push_str(req_line);
            out.push_str("\r\n");
        }
    } else {
        out.push_str(req_line);
        out.push_str("\r\n");
    }

    for line in &lines[1..] {
        if let Some((key, val)) = line.split_once(':') {
            let k_lower = key.trim().to_ascii_lowercase();
            if k_lower == "proxy-authorization" {
                continue;
            }
            if rewrite_absolute_uri_for_origin
                && matches!(
                    k_lower.as_str(),
                    "forwarded"
                        | "x-forwarded-for"
                        | "x-forwarded-host"
                        | "x-forwarded-proto"
                        | "x-real-ip"
                        | "client-ip"
                        | "via"
                )
            {
                continue;
            }
            if force_close && (k_lower == "connection" || k_lower == "proxy-connection") {
                continue;
            }
            if rewrite_absolute_uri_for_origin && k_lower == "proxy-connection" {
                out.push_str(&format!("Connection: {}\r\n", val.trim()));
                continue;
            }
        }
        out.push_str(line);
        out.push_str("\r\n");
    }

    if force_close {
        if !rewrite_absolute_uri_for_origin {
            out.push_str("Proxy-Connection: close\r\n");
        }
        out.push_str("Connection: close\r\n");
    }

    if let Some((u, p)) = auth {
        let creds = format!("{}:{}", u, p);
        let b64 = encode_base64(creds.as_bytes());
        out.push_str(&format!("Proxy-Authorization: Basic {}\r\n", b64));
    }

    out.push_str("\r\n");
    out.into_bytes()
}

pub fn build_socks5_connect_packet(host: &str, port: u16) -> Result<Vec<u8>, String> {
    let mut pkt = Vec::with_capacity(6 + host.len());
    pkt.extend_from_slice(&[0x05, 0x01, 0x00]);

    if let Ok(ip) = host.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) => {
                pkt.push(0x01);
                pkt.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                pkt.push(0x04);
                pkt.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let host_bytes = host.as_bytes();
        if host_bytes.len() > 255 {
            return Err("Hostname too long for SOCKS5".to_string());
        }
        pkt.push(0x03);
        pkt.push(host_bytes.len() as u8);
        pkt.extend_from_slice(host_bytes);
    }

    pkt.extend_from_slice(&port.to_be_bytes());
    Ok(pkt)
}

async fn connect_socks5_upstream_inner(
    cfg: &UpstreamProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let mut upstream = connect_tcp_with_timeout(
        cfg.host.as_str(),
        cfg.port,
        UPSTREAM_CONNECT_TIMEOUT,
        "SOCKS5 proxy connect",
    )
    .await?;

    let has_auth = cfg.username.as_ref().is_some_and(|u| !u.is_empty());

    if has_auth {
        upstream
            .write_all(&[0x05, 0x02, 0x00, 0x02])
            .await
            .map_err(|e| format!("SOCKS5 greeting write error: {}", e))?;
    } else {
        upstream
            .write_all(&[0x05, 0x01, 0x00])
            .await
            .map_err(|e| format!("SOCKS5 greeting write error: {}", e))?;
    }

    let mut method_resp = [0u8; 2];
    upstream
        .read_exact(&mut method_resp)
        .await
        .map_err(|e| format!("SOCKS5 greeting response error: {}", e))?;

    if method_resp[0] != 0x05 {
        return Err("Invalid SOCKS5 server version response".to_string());
    }

    match method_resp[1] {
        0x00 => {}
        0x02 => {
            let user = cfg.username.as_deref().unwrap_or("");
            let pass = cfg.password.as_deref().unwrap_or("");
            let u_bytes = user.as_bytes();
            let p_bytes = pass.as_bytes();
            if u_bytes.len() > 255 || p_bytes.len() > 255 {
                return Err("SOCKS5 credentials exceed 255 bytes".to_string());
            }
            let mut auth_pkt = Vec::with_capacity(3 + u_bytes.len() + p_bytes.len());
            auth_pkt.push(0x01);
            auth_pkt.push(u_bytes.len() as u8);
            auth_pkt.extend_from_slice(u_bytes);
            auth_pkt.push(p_bytes.len() as u8);
            auth_pkt.extend_from_slice(p_bytes);

            upstream
                .write_all(&auth_pkt)
                .await
                .map_err(|e| format!("SOCKS5 auth write error: {}", e))?;

            let mut auth_resp = [0u8; 2];
            upstream
                .read_exact(&mut auth_resp)
                .await
                .map_err(|e| format!("SOCKS5 auth read error: {}", e))?;

            if auth_resp[1] != 0x00 {
                return Err("SOCKS5 authentication rejected by proxy server".to_string());
            }
        }
        0xFF => return Err("SOCKS5 server rejected all authentication methods".to_string()),
        other => return Err(format!("Unsupported SOCKS5 auth method: {}", other)),
    }

    let connect_pkt = build_socks5_connect_packet(target_host, target_port)?;
    upstream
        .write_all(&connect_pkt)
        .await
        .map_err(|e| format!("SOCKS5 CONNECT write error: {}", e))?;

    let mut hdr = [0u8; 4];
    upstream
        .read_exact(&mut hdr)
        .await
        .map_err(|e| format!("SOCKS5 CONNECT reply error: {}", e))?;

    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(format!("SOCKS5 CONNECT failed with reply code {}", hdr[1]));
    }

    match hdr[3] {
        0x01 => {
            let mut tail = [0u8; 6];
            upstream.read_exact(&mut tail).await.map_err(|e| e.to_string())?;
        }
        0x03 => {
            let mut len_buf = [0u8; 1];
            upstream.read_exact(&mut len_buf).await.map_err(|e| e.to_string())?;
            let mut tail = vec![0u8; (len_buf[0] as usize) + 2];
            upstream.read_exact(&mut tail).await.map_err(|e| e.to_string())?;
        }
        0x04 => {
            let mut tail = [0u8; 18];
            upstream.read_exact(&mut tail).await.map_err(|e| e.to_string())?;
        }
        other => return Err(format!("Invalid SOCKS5 reply ATYP: {}", other)),
    }

    Ok(upstream)
}

async fn connect_socks5_upstream(
    cfg: &UpstreamProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    tokio::time::timeout(
        UPSTREAM_HANDSHAKE_TIMEOUT,
        connect_socks5_upstream_inner(cfg, target_host, target_port),
    )
    .await
    .map_err(|_| {
        format!(
            "SOCKS5 handshake to {}:{} timed out",
            cfg.host, cfg.port
        )
    })?
}

async fn send_bad_gateway(client: &mut TcpStream) {
    let _ = client
        .write_all(
            b"HTTP/1.1 502 Bad Gateway\r\nProxy-Connection: close\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        )
        .await;
    let _ = client.flush().await;
    let _ = client.shutdown().await;
}

async fn prepare_direct_or_socks5_stream(
    client: &mut TcpStream,
    stream: &mut TcpStream,
    parsed: &ParsedHttpRequest,
    raw_hdr: &str,
    trailing: &[u8],
    force_close: bool,
) -> Result<(), String> {
    if parsed.is_connect {
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .map_err(|e| format!("Failed writing 200 Connection Established: {}", e))?;
        if !trailing.is_empty() {
            stream.write_all(trailing).await.map_err(|e| e.to_string())?;
        }
    } else {
        let rewritten = build_upstream_http_header(raw_hdr, None, true, force_close);
        stream.write_all(&rewritten).await.map_err(|e| e.to_string())?;
        if !trailing.is_empty() {
            stream.write_all(trailing).await.map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

async fn connect_http_proxy_stream(
    client: &mut TcpStream,
    cfg: &UpstreamProxyConfig,
    parsed: &ParsedHttpRequest,
    raw_hdr: &str,
    trailing: &[u8],
    force_close: bool,
) -> Result<TcpStream, String> {
    let mut stream = connect_tcp_with_timeout(
        cfg.host.as_str(),
        cfg.port,
        UPSTREAM_CONNECT_TIMEOUT,
        "HTTP proxy connect",
    )
    .await?;

    let auth_pair = cfg
        .username
        .as_deref()
        .filter(|u| !u.is_empty())
        .map(|u| (u, cfg.password.as_deref().unwrap_or("")));

    let rewritten = build_upstream_http_header(raw_hdr, auth_pair, false, force_close);
    stream
        .write_all(&rewritten)
        .await
        .map_err(|e| e.to_string())?;

    if !parsed.is_connect {
        if !trailing.is_empty() {
            stream.write_all(trailing).await.map_err(|e| e.to_string())?;
        }
        return Ok(stream);
    }

    // Validate upstream HTTP CONNECT handshake before starting raw tunnel relay
    let mut resp_buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let resp_end = tokio::time::timeout(UPSTREAM_HANDSHAKE_TIMEOUT, async {
        loop {
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|e| format!("HTTP proxy CONNECT reply error: {}", e))?;
            if n == 0 {
                return Err("Upstream HTTP proxy closed during CONNECT handshake".to_string());
            }
            resp_buf.extend_from_slice(&tmp[..n]);
            if let Some(end) = find_header_end(&resp_buf) {
                return Ok(end);
            }
            if resp_buf.len() > 16384 {
                return Err("Upstream HTTP proxy CONNECT header too large".to_string());
            }
        }
    })
    .await
    .map_err(|_| "Upstream HTTP proxy CONNECT reply timed out".to_string())??;

    let status_line = std::str::from_utf8(&resp_buf[..resp_end])
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(502);

    // Never forward upstream 407 Proxy-Authenticate to Chromium (prevents infinite auth dialog/hang)
    if status_code == 407 {
        return Err("Upstream HTTP proxy rejected authentication (407)".to_string());
    }

    if !(200..300).contains(&status_code) {
        let _ = client.write_all(&resp_buf).await;
        return Err(format!("Upstream HTTP proxy CONNECT status {}", status_code));
    }

    // Normalize 200 Connection Established so upstream proxy banners never propagate into the client
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .map_err(|e| format!("Failed forwarding CONNECT reply to browser: {}", e))?;

    if resp_buf.len() > resp_end {
        client
            .write_all(&resp_buf[resp_end..])
            .await
            .map_err(|e| format!("Failed forwarding CONNECT trailing payload: {}", e))?;
    }

    if !trailing.is_empty() {
        stream.write_all(trailing).await.map_err(|e| e.to_string())?;
    }

    Ok(stream)
}

async fn establish_upstream(
    client: &mut TcpStream,
    cfg_opt: Option<UpstreamProxyConfig>,
    parsed: &ParsedHttpRequest,
    raw_hdr: &str,
    trailing: &[u8],
    force_close: bool,
) -> Result<TcpStream, String> {
    match cfg_opt {
        None => {
            let mut stream = connect_tcp_with_timeout(
                parsed.target_host.as_str(),
                parsed.target_port,
                UPSTREAM_CONNECT_TIMEOUT,
                "Direct connect",
            )
            .await?;
            prepare_direct_or_socks5_stream(
                client,
                &mut stream,
                parsed,
                raw_hdr,
                trailing,
                force_close,
            )
            .await?;
            Ok(stream)
        }
        Some(cfg) => match cfg.kind {
            UpstreamProxyType::Socks5 => {
                let mut stream =
                    connect_socks5_upstream(&cfg, &parsed.target_host, parsed.target_port).await?;
                prepare_direct_or_socks5_stream(
                    client,
                    &mut stream,
                    parsed,
                    raw_hdr,
                    trailing,
                    force_close,
                )
                .await?;
                Ok(stream)
            }
            UpstreamProxyType::Http => {
                connect_http_proxy_stream(client, &cfg, parsed, raw_hdr, trailing, force_close)
                    .await
            }
        },
    }
}

async fn handle_client_connection(
    mut client: TcpStream,
    cfg_opt: Option<UpstreamProxyConfig>,
    conn_epoch: u64,
    epoch_ref: Arc<ProxyEpoch>,
) -> Result<(), String> {
    configure_tcp_stream(&client);

    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end;
    let pre_epoch_rx = epoch_ref.subscribe();
    let header_deadline = tokio::time::sleep(HEADER_IDLE_TIMEOUT);
    tokio::pin!(header_deadline);

    loop {
        if epoch_ref.current() != conn_epoch {
            return Err("Proxy bridge epoch rotated".to_string());
        }
        tokio::select! {
            _ = &mut header_deadline => {
                return Err("Timed out waiting for browser HTTP header".to_string());
            }
            _ = wait_for_epoch_change(pre_epoch_rx.clone(), conn_epoch) => {
                return Err("Proxy bridge epoch rotated".to_string());
            }
            read_res = client.read(&mut tmp) => {
                let n = read_res.map_err(|e| format!("Read error from browser: {}", e))?;
                if n == 0 {
                    return Err("Browser closed connection before completing HTTP header".to_string());
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(end) = find_header_end(&buf) {
                    header_end = end;
                    break;
                }
                if buf.len() > 65536 {
                    return Err("HTTP header too large".to_string());
                }
            }
        }
    }

    let parsed = parse_http_proxy_request(&buf, header_end)?;
    let trailing = &buf[header_end..];
    let raw_hdr = std::str::from_utf8(&buf[..header_end]).unwrap_or("");
    let force_close = !parsed.is_connect && !is_websocket_upgrade(raw_hdr);

    let mut upstream = match establish_upstream(
        &mut client,
        cfg_opt,
        &parsed,
        raw_hdr,
        trailing,
        force_close,
    )
    .await
    {
        Ok(stream) => stream,
        Err(e) => {
            send_bad_gateway(&mut client).await;
            return Err(e);
        }
    };

    // Event-driven tunnel relay: never poll or cancel `copy_bidirectional` unless epoch actually bumps
    let epoch_rx = epoch_ref.subscribe();
    tokio::select! {
        res = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {
            if let Err(e) = res {
                tracing::debug!("Proxy bridge tunnel ended: {}", e);
            }
        }
        _ = wait_for_epoch_change(epoch_rx, conn_epoch) => {
            tracing::debug!("Closing stale proxy bridge tunnel due to proxy refresh/switch");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_base64_encode() {
        assert_eq!(encode_base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(b"a"), "YQ==");
    }

    #[test]
    fn test_parse_http_proxy_requests() {
        let connect_req = b"CONNECT api.ipify.org:443 HTTP/1.1\r\nHost: api.ipify.org:443\r\n\r\n";
        let parsed = parse_http_proxy_request(connect_req, connect_req.len()).unwrap();
        assert!(parsed.is_connect);
        assert_eq!(parsed.target_host, "api.ipify.org");
        assert_eq!(parsed.target_port, 443);

        let get_req = b"GET http://example.com:8080/check HTTP/1.1\r\nHost: example.com:8080\r\nProxy-Connection: keep-alive\r\nProxy-Authorization: Basic old\r\n\r\n";
        let parsed2 = parse_http_proxy_request(get_req, get_req.len()).unwrap();
        assert!(!parsed2.is_connect);
        assert_eq!(parsed2.target_host, "example.com");
        assert_eq!(parsed2.target_port, 8080);

        let rebuilt = String::from_utf8(build_upstream_http_header(
            std::str::from_utf8(get_req).unwrap(),
            Some(("u", "p")),
            false,
            true,
        ))
        .unwrap();
        assert!(rebuilt.contains("Proxy-Authorization: Basic dTpw"));
        assert!(!rebuilt.contains("Basic old"));
        assert!(rebuilt.contains("Proxy-Connection: close\r\n"));
        assert!(rebuilt.contains("Connection: close\r\n"));
        assert!(!rebuilt.contains("keep-alive"));
    }

    #[test]
    fn test_socks5_domain_packet_forces_remote_dns() {
        let pkt = build_socks5_connect_packet("whoer.net", 443).unwrap();
        assert_eq!(pkt[0], 0x05);
        assert_eq!(pkt[1], 0x01);
        assert_eq!(pkt[3], 0x03);
        assert_eq!(pkt[4], 9);
        assert_eq!(&pkt[5..14], b"whoer.net");
        assert_eq!(&pkt[14..16], &[0x01, 0xBB]);
    }

    #[tokio::test]
    async fn test_proxy_epoch_wait_fires_only_on_bump() {
        let ep = Arc::new(ProxyEpoch::new(1));
        let rx = ep.subscribe();
        assert_eq!(ep.current(), 1);

        // Must not fire before bump
        let timed = tokio::time::timeout(
            Duration::from_millis(40),
            wait_for_epoch_change(rx.clone(), 1),
        )
        .await;
        assert!(timed.is_err());

        ep.bump();
        assert_eq!(ep.current(), 2);

        // Must wake immediately after bump
        let woken = tokio::time::timeout(
            Duration::from_millis(100),
            wait_for_epoch_change(rx, 1),
        )
        .await;
        assert!(woken.is_ok());
    }

    #[tokio::test]
    async fn test_proxy_bridge_tunnel_integrity_across_slow_transfer() {
        let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = echo_listener.local_addr().unwrap().port();

        tokio::spawn(async move {
            if let Ok((mut sock, _)) = echo_listener.accept().await {
                for chunk_idx in 0..8u8 {
                    let block = vec![chunk_idx.wrapping_add(b'A'); 16384];
                    if sock.write_all(&block).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(90)).await;
                }
                let _ = sock.shutdown().await;
            }
        });

        let mut bridge = start_proxy_bridge(None).await.unwrap();
        let mut client = TcpStream::connect(("127.0.0.1", bridge.local_port))
            .await
            .unwrap();
        let req = format!(
            "CONNECT 127.0.0.1:{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            target_port, target_port
        );
        client.write_all(req.as_bytes()).await.unwrap();

        let mut all = Vec::new();
        let mut tmp = [0u8; 4096];
        let hdr_end = loop {
            let n = client.read(&mut tmp).await.unwrap();
            assert!(n > 0);
            all.extend_from_slice(&tmp[..n]);
            if let Some(end) = find_header_end(&all) {
                break end;
            }
        };
        let hdr_str = std::str::from_utf8(&all[..hdr_end]).unwrap();
        assert!(hdr_str.contains("200 Connection Established"));

        let mut payload = all[hdr_end..].to_vec();
        client.read_to_end(&mut payload).await.unwrap();

        assert_eq!(payload.len(), 8 * 16384);
        for chunk_idx in 0..8usize {
            let expected_byte = (chunk_idx as u8).wrapping_add(b'A');
            assert!(
                payload[chunk_idx * 16384..(chunk_idx + 1) * 16384]
                    .iter()
                    .all(|&b| b == expected_byte),
                "Byte mismatch in streamed chunk {}",
                chunk_idx
            );
        }

        bridge.stop();
    }
}
