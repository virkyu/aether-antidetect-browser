use std::path::PathBuf;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::{sqlite::SqliteConnectOptions, Row, SqlitePool};
use std::str::FromStr;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityLogEntry {
    pub id: String,
    pub timestamp: String,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<String>,
    pub entity_name: Option<String>,
    pub details: Option<String>,
    pub status: String,
}

pub async fn init_db() -> Result<SqlitePool, Box<dyn std::error::Error>> {
    let mut data_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    data_dir.push(".aether");
    tokio::fs::create_dir_all(&data_dir).await?;

    let db_path = data_dir.join("aether.db");
    let db_url = format!("sqlite://{}", db_path.to_string_lossy());

    let options = SqliteConnectOptions::from_str(&db_url)?
        .create_if_missing(true);

    let pool = SqlitePool::connect_with(options).await?;

    // Create tables
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS profiles (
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

        CREATE TABLE IF NOT EXISTS proxies (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            protocol TEXT NOT NULL,
            host TEXT NOT NULL,
            port INTEGER NOT NULL,
            username TEXT,
            password TEXT,
            rotation_url TEXT,
            status TEXT NOT NULL DEFAULT 'untested',
            latency_ms INTEGER,
            exit_ip TEXT,
            country_code TEXT,
            country_name TEXT,
            last_checked_at TEXT,
            error_message TEXT,
            tags TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS app_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS activity_logs (
            id TEXT PRIMARY KEY,
            timestamp TEXT NOT NULL,
            action TEXT NOT NULL,
            entity_type TEXT NOT NULL,
            entity_id TEXT,
            entity_name TEXT,
            details TEXT,
            status TEXT NOT NULL
        );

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
        "#
    )
    .execute(&pool)
    .await?;

    // Non-destructive migration for existing databases
    let _ = sqlx::query("ALTER TABLE proxies ADD COLUMN rotation_url TEXT;")
        .execute(&pool)
        .await;

    tracing::info!("SQLite database initialized successfully at {:?}", db_path);
    Ok(pool)
}

pub async fn ensure_activity_logs_table(pool: &SqlitePool) -> Result<(), String> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS activity_logs (
            id TEXT PRIMARY KEY,
            timestamp TEXT NOT NULL,
            action TEXT NOT NULL,
            entity_type TEXT NOT NULL,
            entity_id TEXT,
            entity_name TEXT,
            details TEXT,
            status TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_activity_logs_ts
            ON activity_logs (timestamp DESC);
        "#,
    )
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn record_activity_log(
    pool: &SqlitePool,
    action: &str,
    entity_type: &str,
    entity_id: Option<&str>,
    entity_name: Option<&str>,
    details: Option<&str>,
    status: &str,
) -> Result<(), String> {
    ensure_activity_logs_table(pool).await?;
    let id = Uuid::new_v4().to_string();
    let ts = Utc::now().to_rfc3339();

    sqlx::query(
        r#"
        INSERT INTO activity_logs (id, timestamp, action, entity_type, entity_id, entity_name, details, status)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(id)
    .bind(ts)
    .bind(action)
    .bind(entity_type)
    .bind(entity_id)
    .bind(entity_name)
    .bind(details)
    .bind(status)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;

    let _ = sqlx::query(
        "DELETE FROM activity_logs WHERE id NOT IN (SELECT id FROM activity_logs ORDER BY timestamp DESC, rowid DESC LIMIT 500)",
    )
    .execute(pool)
    .await;

    Ok(())
}

pub async fn load_activity_logs(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<ActivityLogEntry>, String> {
    ensure_activity_logs_table(pool).await?;
    let capped = limit.clamp(1, 500);
    let rows = sqlx::query(
        r#"
        SELECT id, timestamp, action, entity_type, entity_id, entity_name, details, status
        FROM activity_logs
        ORDER BY timestamp DESC, rowid DESC
        LIMIT ?
        "#,
    )
    .bind(capped)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(|row| ActivityLogEntry {
            id: row.get("id"),
            timestamp: row.get("timestamp"),
            action: row.get("action"),
            entity_type: row.get("entity_type"),
            entity_id: row.get("entity_id"),
            entity_name: row.get("entity_name"),
            details: row.get("details"),
            status: row.get("status"),
        })
        .collect())
}

pub async fn clear_activity_logs_db(pool: &SqlitePool) -> Result<(), String> {
    ensure_activity_logs_table(pool).await?;
    sqlx::query("DELETE FROM activity_logs")
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}
