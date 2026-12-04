//! Native preview server for the website: the same pages and JSON as the Worker,
//! served by plain Axum on localhost. Reads the preview file, or Neon directly.
//!
//! ```text
//! cargo run -p wws-web --features preview --bin wws-preview                # fixtures/preview.json
//! cargo run -p wws-web --features preview --bin wws-preview -- --database  # DATABASE_URL from .env
//! ```

use std::{net::SocketAddr, sync::Arc};

use axum::{
    extract::{Path, State},
    response::Response,
    routing::get,
    Router,
};
use chrono::NaiveDate;
use tokio_postgres::Client;
use wws_web::{model::Weekend, pages::WeekendLink, site, source};

enum Data {
    File(Vec<Weekend>),
    Db(Client),
}

type App = Arc<Data>;

impl Data {
    async fn links(&self) -> Result<Vec<WeekendLink>, String> {
        match self {
            Data::File(ws) => {
                let mut l: Vec<_> = ws.iter().map(WeekendLink::of).collect();
                l.sort_by_key(|w| std::cmp::Reverse(w.friday_date));
                Ok(l)
            }
            Data::Db(c) => source::weekend_links(c).await,
        }
    }

    async fn one(&self, date: Option<NaiveDate>) -> Result<Option<Weekend>, String> {
        match self {
            Data::File(ws) => Ok(match date {
                Some(d) => ws.iter().find(|w| w.friday_date == d).cloned(),
                None => site::latest_of(ws),
            }),
            Data::Db(c) => {
                let date = match date {
                    Some(d) => d,
                    None => match source::weekend_links(c).await?.first() {
                        Some(l) => l.friday_date,
                        None => return Ok(None),
                    },
                };
                Ok(source::weekends(c, Some(date)).await?.into_iter().next())
            }
        }
    }

    async fn stock(&self, symbol: &str) -> Result<Vec<Weekend>, String> {
        match self {
            Data::File(ws) => Ok(ws.clone()),
            Data::Db(c) => source::stock_weekends(c, symbol).await,
        }
    }

    async fn all(&self) -> Result<Vec<Weekend>, String> {
        match self {
            Data::File(ws) => Ok(ws.clone()),
            Data::Db(c) => source::weekends(c, None).await,
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = dotenvy::dotenv();
    let mut args = std::env::args().skip(1);
    let mut file = "crates/web/fixtures/preview.json".to_string();
    let mut use_db = false;
    let mut port: u16 = 8787;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--database" => use_db = true,
            "--file" => file = args.next().expect("--file <path>"),
            "--port" => port = args.next().expect("--port <n>").parse()?,
            other => anyhow::bail!("unknown argument {other} (use --file, --database, --port)"),
        }
    }

    let data = if use_db {
        let url = std::env::var("DATABASE_URL")?;
        println!("Reading Neon (DATABASE_URL)");
        Data::Db(wws_db::connect(&url).await?)
    } else {
        let text = std::fs::read_to_string(&file)?;
        println!("Reading {file}");
        Data::File(source::from_json(&text)?)
    };

    let app = Router::new()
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
        .fallback(|| async { site::not_found() })
        .with_state(Arc::new(data));

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    println!("Preview at http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

async fn home(State(d): State<App>) -> Response {
    site::weekend(d.links().await, d.one(None).await)
}

async fn weekend(State(d): State<App>, Path(date): Path<String>) -> Response {
    match date.parse() {
        Ok(date) => site::weekend(d.links().await, d.one(Some(date)).await),
        Err(_) => site::not_found(),
    }
}

async fn scorecard(State(d): State<App>) -> Response {
    site::scorecard(d.all().await)
}

async fn embed_weekend(State(d): State<App>, Path(file): Path<String>) -> Response {
    match site::strip_ext(&file, ".svg").and_then(|s| s.parse().ok()) {
        Some(date) => site::embed_weekend(d.one(Some(date)).await),
        None => site::not_found(),
    }
}

async fn embed_stock(State(d): State<App>, Path(file): Path<String>) -> Response {
    match site::strip_ext(&file, ".svg").filter(|s| site::valid_symbol(s)) {
        Some(symbol) => site::embed_stock(symbol, d.stock(symbol).await),
        None => site::not_found(),
    }
}

async fn stock(State(d): State<App>, Path(symbol): Path<String>) -> Response {
    if !site::valid_symbol(&symbol) {
        return site::not_found();
    }
    site::stock(&symbol, d.stock(&symbol).await)
}

async fn api_stock(State(d): State<App>, Path(symbol): Path<String>) -> Response {
    site::api_stock(&symbol, d.stock(&symbol).await)
}

async fn api_latest(State(d): State<App>) -> Response {
    site::api_weekend(d.one(None).await)
}

async fn api_weekend(State(d): State<App>, Path(date): Path<String>) -> Response {
    match date.parse() {
        Ok(date) => site::api_weekend(d.one(Some(date)).await),
        Err(_) => site::api_weekend(Ok(None)),
    }
}
