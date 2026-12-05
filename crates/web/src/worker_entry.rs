//! Cloudflare Worker entry point: an Axum router inside the fetch handler.
//! A request that misses the in-memory cache opens one connection through
//! Hyperdrive (which pools them).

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

use crate::model::Weekend;
use crate::pages::{DbProbe, ProbePage, WeekendLink};
use crate::site::Loaded;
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
    let (links, w) = with_links(&state.env, Query::Latest).await;
    site::weekend(links, w)
}

#[worker::send]
async fn weekend(State(state): State<AppState>, Path(date): Path<String>) -> Response {
    let Ok(date) = date.parse::<NaiveDate>() else {
        return site::not_found();
    };
    let (links, w) = with_links(&state.env, Query::Date(date)).await;
    site::weekend(links, w)
}

#[worker::send]
async fn scorecard(State(state): State<AppState>) -> Response {
    site::scorecard(weekends(&state.env, &Query::All).await)
}

#[worker::send]
async fn api_latest(State(state): State<AppState>) -> Response {
    site::api_weekend(first(weekends(&state.env, &Query::Latest).await))
}

#[worker::send]
async fn api_weekend(State(state): State<AppState>, Path(date): Path<String>) -> Response {
    let Ok(date) = date.parse::<NaiveDate>() else {
        return site::api_weekend(Ok(None));
    };
    site::api_weekend(first(weekends(&state.env, &Query::Date(date)).await))
}

#[worker::send]
async fn embed_weekend(State(state): State<AppState>, Path(file): Path<String>) -> Response {
    let Some(date) = site::strip_ext(&file, ".svg").and_then(|d| d.parse::<NaiveDate>().ok())
    else {
        return site::not_found();
    };
    site::embed_weekend(first(weekends(&state.env, &Query::Date(date)).await))
}

#[worker::send]
async fn embed_stock(State(state): State<AppState>, Path(file): Path<String>) -> Response {
    let Some(symbol) = site::strip_ext(&file, ".svg").filter(|s| site::valid_symbol(s)) else {
        return site::not_found();
    };
    let ws = weekends(&state.env, &Query::Stock(symbol.to_ascii_uppercase())).await;
    site::embed_stock(symbol, ws)
}

#[worker::send]
async fn stock(State(state): State<AppState>, Path(symbol): Path<String>) -> Response {
    if !site::valid_symbol(&symbol) {
        return site::not_found();
    }
    let ws = weekends(&state.env, &Query::Stock(symbol.to_ascii_uppercase())).await;
    site::stock(&symbol, ws)
}

#[worker::send]
async fn api_stock(State(state): State<AppState>, Path(symbol): Path<String>) -> Response {
    if !site::valid_symbol(&symbol) {
        return site::api_stock(&symbol, Ok(Vec::new()));
    }
    let ws = weekends(&state.env, &Query::Stock(symbol.to_ascii_uppercase())).await;
    site::api_stock(&symbol, ws)
}

/// What a page needs from the database. Each has its own cache key.
enum Query {
    All,
    Latest,
    Date(NaiveDate),
    /// Upper-cased symbol (the SQL compares upper-cased, so the result is the same).
    Stock(String),
}

impl Query {
    fn key(&self) -> String {
        match self {
            Query::All => "all".into(),
            Query::Latest => "latest".into(),
            Query::Date(d) => format!("w:{d}"),
            Query::Stock(s) => format!("s:{s}"),
        }
    }

    async fn fetch(&self, client: &Client) -> Loaded<Vec<Weekend>> {
        let r = match self {
            Query::All => source::weekends(client, None).await,
            Query::Latest => source::latest(client).await,
            Query::Date(d) => source::weekends(client, Some(*d)).await,
            Query::Stock(s) => source::stock_weekends(client, s).await,
        };
        if let Ok(v) = &r {
            memo::put_weekends(self.key(), v.clone());
        }
        r
    }
}

fn first(ws: Loaded<Vec<Weekend>>) -> Loaded<Option<Weekend>> {
    ws.map(|v| v.into_iter().next())
}

/// Weekends for `q`, from memory when fresh, else from Neon.
async fn weekends(env: &Env, q: &Query) -> Loaded<Vec<Weekend>> {
    if let Some(v) = memo::weekends(&q.key()) {
        return Ok(v);
    }
    let client = connect(env).await?;
    q.fetch(&client).await
}

/// The weekend switcher's links plus one weekend. On a miss both queries go
/// out together on one connection, so the page waits for one round trip.
async fn with_links(env: &Env, q: Query) -> (Loaded<Vec<WeekendLink>>, Loaded<Option<Weekend>>) {
    let links = memo::links();
    let ws = memo::weekends(&q.key());
    if let (Some(l), Some(w)) = (&links, &ws) {
        return (Ok(l.clone()), Ok(w.first().cloned()));
    }
    let client = match connect(env).await {
        Ok(c) => c,
        Err(e) => return (Err(e.clone()), Err(e)),
    };
    let lf = async {
        match links {
            Some(l) => Ok(l),
            None => {
                let r = source::weekend_links(&client).await;
                if let Ok(l) = &r {
                    memo::put_links(l.clone());
                }
                r
            }
        }
    };
    let wf = async {
        match ws {
            Some(w) => Ok(w),
            None => q.fetch(&client).await,
        }
    };
    let (l, w) = futures_util::future::join(lf, wf).await;
    (l, first(w))
}

/// Query results kept in this Worker isolate's memory for a minute. Cloudflare's
/// page cache does nothing on workers.dev addresses, so this is the cache: a
/// visitor clicking around is served from memory instead of a trip to Neon in
/// Ohio. Errors are never kept.
mod memo {
    use std::{cell::RefCell, collections::HashMap};

    use crate::model::Weekend;
    use crate::pages::WeekendLink;

    const TTL_MS: u64 = 60_000;
    /// Junk dates that 404 are cached too; clear rather than grow without bound.
    const MAX_KEYS: usize = 400;

    thread_local! {
        static LINKS: RefCell<Option<(u64, Vec<WeekendLink>)>> = const { RefCell::new(None) };
        static WEEKENDS: RefCell<HashMap<String, (u64, Vec<Weekend>)>> = RefCell::new(HashMap::new());
    }

    fn now() -> u64 {
        worker::Date::now().as_millis()
    }

    fn fresh(at: u64) -> bool {
        now().saturating_sub(at) < TTL_MS
    }

    pub fn links() -> Option<Vec<WeekendLink>> {
        LINKS.with(|c| match &*c.borrow() {
            Some((at, v)) if fresh(*at) => Some(v.clone()),
            _ => None,
        })
    }

    pub fn put_links(v: Vec<WeekendLink>) {
        LINKS.with(|c| *c.borrow_mut() = Some((now(), v)));
    }

    pub fn weekends(key: &str) -> Option<Vec<Weekend>> {
        WEEKENDS.with(|c| match c.borrow().get(key) {
            Some((at, v)) if fresh(*at) => Some(v.clone()),
            _ => None,
        })
    }

    pub fn put_weekends(key: String, v: Vec<Weekend>) {
        WEEKENDS.with(|c| {
            let mut m = c.borrow_mut();
            if m.len() >= MAX_KEYS {
                m.clear();
            }
            m.insert(key, (now(), v));
        });
    }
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
