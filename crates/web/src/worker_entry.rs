//! Cloudflare Worker entry point: an Axum router inside the fetch handler.
//! Each request opens one connection through Hyperdrive (which pools them).

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Response,
    routing::get,
    Router,
};
use chrono::NaiveDate;
use tokio_postgres::Client;
use worker::{event, send::SendWrapper, Context, Env, HttpRequest};

use crate::pages::{DbProbe, ProbePage};
use crate::{site, source};

/// Hyperdrive binding name, see wrangler.toml.
const DB_BINDING: &str = "DB";

#[derive(Clone)]
struct AppState {
    env: SendWrapper<Env>,
}

fn router(env: Env) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/weekends/{date}", get(weekend))
        .route("/scorecard", get(scorecard))
        .route("/stocks/{symbol}", get(stock))
        .route("/embed/weekends/{file}", get(embed_weekend))
        .route("/embed/stocks/{file}", get(embed_stock))
        .route("/api/stocks/{symbol}", get(api_stock))
        .route("/methodology", get(|| async { site::methodology() }))
        .route("/api/weekends/latest", get(api_latest))
        .route("/api/weekends/{date}", get(api_weekend))
        .route("/static/style.css", get(|| async { site::style() }))
        .route("/healthz", get(|| async { "ok" }))
        .route("/_probe", get(probe))
        .fallback(|| async { site::not_found() })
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
async fn home(State(state): State<AppState>) -> Response {
    let client = match connect(&state.env).await {
        Ok(c) => c,
        Err(e) => return site::weekend(Err(e), Ok(None)),
    };
    let links = source::weekend_links(&client).await;
    let latest = match &links {
        Ok(l) => match l.first() {
            Some(first) => one(&client, first.friday_date).await,
            None => Ok(None),
        },
        Err(e) => Err(e.clone()),
    };
    site::weekend(links, latest)
}

#[worker::send]
async fn weekend(State(state): State<AppState>, Path(date): Path<String>) -> Response {
    let Ok(date) = date.parse::<NaiveDate>() else {
        return site::not_found();
    };
    let client = match connect(&state.env).await {
        Ok(c) => c,
        Err(e) => return site::weekend(Err(e), Ok(None)),
    };
    let links = source::weekend_links(&client).await;
    let w = one(&client, date).await;
    site::weekend(links, w)
}

#[worker::send]
async fn scorecard(State(state): State<AppState>) -> Response {
    let ws = match connect(&state.env).await {
        Ok(client) => source::weekends(&client, None).await,
        Err(e) => Err(e),
    };
    site::scorecard(ws)
}

#[worker::send]
async fn api_latest(State(state): State<AppState>) -> Response {
    let w = match connect(&state.env).await {
        Ok(client) => match source::weekend_links(&client).await {
            Ok(l) => match l.first() {
                Some(first) => one(&client, first.friday_date).await,
                None => Ok(None),
            },
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    };
    site::api_weekend(w)
}

#[worker::send]
async fn api_weekend(State(state): State<AppState>, Path(date): Path<String>) -> Response {
    let Ok(date) = date.parse::<NaiveDate>() else {
        return site::api_weekend(Ok(None));
    };
    let w = match connect(&state.env).await {
        Ok(client) => one(&client, date).await,
        Err(e) => Err(e),
    };
    site::api_weekend(w)
}

#[worker::send]
async fn embed_weekend(State(state): State<AppState>, Path(file): Path<String>) -> Response {
    let Some(date) = site::strip_ext(&file, ".svg").and_then(|d| d.parse::<NaiveDate>().ok())
    else {
        return site::not_found();
    };
    let w = match connect(&state.env).await {
        Ok(client) => one(&client, date).await,
        Err(e) => Err(e),
    };
    site::embed_weekend(w)
}

#[worker::send]
async fn embed_stock(State(state): State<AppState>, Path(file): Path<String>) -> Response {
    let Some(symbol) = site::strip_ext(&file, ".svg").filter(|s| site::valid_symbol(s)) else {
        return site::not_found();
    };
    let ws = match connect(&state.env).await {
        Ok(client) => source::stock_weekends(&client, symbol).await,
        Err(e) => Err(e),
    };
    site::embed_stock(symbol, ws)
}

#[worker::send]
async fn stock(State(state): State<AppState>, Path(symbol): Path<String>) -> Response {
    if !site::valid_symbol(&symbol) {
        return site::not_found();
    }
    let ws = match connect(&state.env).await {
        Ok(client) => source::stock_weekends(&client, &symbol).await,
        Err(e) => Err(e),
    };
    site::stock(&symbol, ws)
}

#[worker::send]
async fn api_stock(State(state): State<AppState>, Path(symbol): Path<String>) -> Response {
    if !site::valid_symbol(&symbol) {
        return site::api_stock(&symbol, Ok(Vec::new()));
    }
    let ws = match connect(&state.env).await {
        Ok(client) => source::stock_weekends(&client, &symbol).await,
        Err(e) => Err(e),
    };
    site::api_stock(&symbol, ws)
}

async fn one(client: &Client, date: NaiveDate) -> Result<Option<crate::model::Weekend>, String> {
    Ok(source::weekends(client, Some(date))
        .await?
        .into_iter()
        .next())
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
    site::page(status, &page)
}

/// Opens one connection through Hyperdrive.
async fn connect(env: &Env) -> Result<Client, String> {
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
    Ok(client)
}

async fn read_probe(env: &Env) -> Result<DbProbe, String> {
    let client = connect(env).await?;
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
