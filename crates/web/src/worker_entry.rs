//! Cloudflare Worker entry point: an Axum router inside the fetch handler.

use askama::Template;
use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use worker::{event, send::SendWrapper, Context, Env, HttpRequest};

use crate::pages::{DbProbe, ProbePage};

/// Hyperdrive binding name, see wrangler.toml.
const DB_BINDING: &str = "DB";

#[derive(Clone)]
struct AppState {
    env: SendWrapper<Env>,
}

fn router(env: Env) -> Router {
    Router::new()
        .route("/", get(probe))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(AppState {
            env: SendWrapper::new(env),
        })
}

#[event(fetch)]
async fn fetch(
    req: HttpRequest,
    env: Env,
    _ctx: Context,
) -> worker::Result<axum::http::Response<axum::body::Body>> {
    use tower_service::Service;
    Ok(router(env).call(req).await?)
}

#[worker::send]
async fn probe(State(state): State<AppState>) -> Response {
    let page = ProbePage {
        probe: read_probe(&state.env).await,
    };
    let status = if page.probe.is_ok() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    match page.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CONTENT_TYPE, "text/plain")],
            format!("template error: {e}"),
        )
            .into_response(),
    }
}

/// Opens one connection through Hyperdrive and reads one row.
async fn read_probe(env: &Env) -> Result<DbProbe, String> {
    let hyperdrive = env.hyperdrive(DB_BINDING).map_err(|e| e.to_string())?;
    let config: tokio_postgres::Config = hyperdrive
        .connection_string()
        .parse()
        .map_err(|e: tokio_postgres::Error| e.to_string())?;
    // Hyperdrive's own socket: TLS to Neon is handled by Hyperdrive.
    let socket = hyperdrive.connect().map_err(|e| e.to_string())?;
    let (client, connection) = config
        .connect_raw(socket, tokio_postgres::NoTls)
        .await
        .map_err(|e| e.to_string())?;
    worker::wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = connection.await {
            worker::console_error!("postgres connection error: {e}");
        }
    });

    // query_typed sends parse, bind and execute in one round trip with an unnamed
    // statement. Named prepared statements (query/query_one) fail intermittently
    // through Hyperdrive's connection pool: "unexpected message from server".
    let rows = client
        .query_typed(
            "select current_database()::text, version()::text, now()::text",
            &[],
        )
        .await
        .map_err(|e| e.to_string())?;
    let row = rows.first().ok_or("query returned no rows")?;
    Ok(DbProbe {
        database: row.get(0),
        server_version: row.get(1),
        server_time: row.get(2),
    })
}
