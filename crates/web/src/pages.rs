//! Askama page types. Platform-independent so the Render fallback can reuse them.

use askama::Template;

/// One row read from the database, shown by the Q-23 spike page.
#[derive(Debug, Clone)]
pub struct DbProbe {
    pub database: String,
    pub server_version: String,
    pub server_time: String,
}

#[derive(Template)]
#[template(path = "probe.html")]
pub struct ProbePage {
    pub probe: Result<DbProbe, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_ok_and_error() {
        let ok = ProbePage {
            probe: Ok(DbProbe {
                database: "neondb".into(),
                server_version: "PostgreSQL 17".into(),
                server_time: "2026-12-03 13:00:00+00".into(),
            }),
        }
        .render()
        .unwrap();
        assert!(ok.contains("neondb"));

        let err = ProbePage {
            probe: Err("<boom>".into()),
        }
        .render()
        .unwrap();
        assert!(err.contains("&#60;boom&#62;") || err.contains("&lt;boom&gt;"));
    }
}
