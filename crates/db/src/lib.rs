//! Database access for the jobs: connect to Neon over TLS and apply migrations.
//!
//! Q-22 (answered 3 Dec): rust-postgres (`tokio-postgres`) everywhere. The
//! website uses the same client through Hyperdrive inside the Worker.

pub mod live;
pub mod market;
mod migrate;
pub mod registry;

pub use migrate::{migrate, Applied, MIGRATIONS};
pub use tokio_postgres::Client;

use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Postgres(#[from] tokio_postgres::Error),
    #[error("DATABASE_URL must be a URL starting with postgresql:// ({len} characters given; value not shown)")]
    BadUrl { len: usize },
    #[error("migration {version} was changed after it was applied (checksum {applied} in db, {current} in repo)")]
    MigrationChanged {
        version: i32,
        applied: String,
        current: String,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

/// Trims whitespace and one pair of surrounding quotes, and insists on the URL
/// form. tokio-postgres's own parse errors echo part of the string, which can
/// leak the host or credentials into public CI logs, so a malformed value is
/// rejected here without repeating any of it.
fn normalize_url(raw: &str) -> Result<&str> {
    let s = raw.trim();
    let s = ['"', '\'']
        .iter()
        .find_map(|q| s.strip_prefix(*q).and_then(|t| t.strip_suffix(*q)))
        .unwrap_or(s)
        .trim();
    if s.starts_with("postgresql://") || s.starts_with("postgres://") {
        Ok(s)
    } else {
        Err(Error::BadUrl { len: raw.len() })
    }
}

/// Connects with TLS verified against Mozilla's roots (works for Neon and in CI
/// without system OpenSSL). The connection task runs on the current Tokio runtime.
pub async fn connect(database_url: &str) -> Result<Client> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("ring supports the default TLS versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    let tls = tokio_postgres_rustls::MakeRustlsConnect::new(config);

    let database_url = normalize_url(database_url)?;
    let (client, connection) = tokio_postgres::connect(database_url, tls).await?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::error!("postgres connection error: {e}");
        }
    });
    Ok(client)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url_accepts_quoted_and_rejects_without_echo() {
        let u = "postgresql://u:p@h/db?sslmode=require";
        assert_eq!(normalize_url(u).unwrap(), u);
        assert_eq!(normalize_url(&format!("\"{u}\"")).unwrap(), u);
        assert_eq!(normalize_url(&format!(" '{u}'\n")).unwrap(), u);

        let bad = "psql 'postgresql://u:secret@h/db'";
        let msg = normalize_url(bad).unwrap_err().to_string();
        assert!(!msg.contains("secret") && !msg.contains("h/db"), "{msg}");
    }
}
