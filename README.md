# Weekend Wall Street

Sunday-night forecasts of where each tokenized US stock (xStocks on Solana) re-pegs on
Monday, read from how the token trades over the weekend. Mint and redeem pause over
the weekend and resume at the open, when arbitrage pulls the token back to the stock.
Every forecast is scored against the token's own price after Monday's open, and the
track record is public, misses included. Every number comes from CoinGecko onchain data.

**Live app:** https://app.weekendwallstreet.workers.dev
(scorecard, weekend pages and methodology; [JSON API](#website-cloudflare-worker) under the same host).

**Demo video (2:19):** https://youtu.be/imEsbQibftU  
**Write-up:** [docs/submission.md](docs/submission.md)

> **How this differs from the Builder Kit.** The Long Tail Builder Kit's "Tokenized
> stocks on Solana" recipe is a market-structure snapshot: how much of each stock is
> tokenized, every issuer side by side, and where each trades on Solana. Weekend Wall
> Street uses none of its code. It answers a different question over time: does a
> tokenized stock's weekend move on Solana predict where it re-pegs after Monday's open?
> It freezes a forecast every Sunday, scores it every Monday, and publishes the track
> record, with headline results from a holdout period it was never tuned on, misses
> included.

> **Status:** live, built for the Long Tail hackathon. Parameters are final and the holdout
> has run once (see *Method*). The first live weekend (5–6 Dec 2026) was frozen before the
> open and scored after it: direction right on 13 of 30 (43.3%), skill 0.00, no better than
> the naive guess. Backtest forecasts are labelled "backtested"; the immutability guarantee
> (N-1) applies to live forecasts.
>
> Monday is scored on the token's own price after the open (T_M), not on an equity
> open: no free equities source allows showing its prices publicly. No equity price is
> fetched, stored or shown (N-9); CoinGecko is the only data source.

## Screenshots

**Holdout scorecard:** 22 weekends the method was never tuned on.

![Holdout scorecard: skill +0.09, direction right 63.2% on 601 forecasts, with results by weekend and by stock](docs/screenshots/scorecard-holdout.png)

**First live weekend, 5–6 Dec 2026:** a weak one, shown as it is.

![Live weekends on the scorecard: skill 0.00, direction right 43.3%](docs/screenshots/scorecard-live.png)

![Weekend of 4 Dec 2026: forecast against outcome chart, then the first rows of the scored table](docs/screenshots/weekend-2026-12-04.png)

**Methodology:** where each price comes from and how it is scored.

![Methodology page: prices, CoinGecko endpoints, and the forecast and skill formulas](docs/screenshots/methodology-prices.png)

## Try it: replay a weekend (no API key, no database)

Needs only Rust (`rust-toolchain.toml` picks the version):

```bash
cargo run --release -p wws-cli -- replay --fixture data/replay/2026-11-20.json --params-file params/backtest.json
```

This rebuilds the weekend of 20–23 Nov 2026 (a holdout weekend) for every in-scope
stock from the CoinGecko responses recorded in `data/replay/2026-11-20.json`. It runs the
same code path as the live jobs, with the client answering from the file instead of the
network: forecast (T_F, T_S, ĝ), trust label, and the Monday score (T_M, g, hit).
`params/backtest.json` holds the committed parameters the published holdout used, so the
output matches the scorecard. The flags' defaults equal that file (a test keeps them in
step), so the command gives the same output without it. Leave the file out to try your own
trust and pricing flags offline, e.g. `--min-volume 50000 --symbols NVDAX TSLAX` (see
`wws replay --help`).
Pool choice and the request window are fixed when the file is recorded; a request it
doesn't hold is an error, never a live call.

> **An unusual weekend.** 20–23 Nov 2026 was a very volatile week, and the first row
> shows it: NVDAx's token went from 129.84 at Friday's close (T_F, 3-hour VWAP) to 168.08
> after Monday's open (T_M), +29.5%. That is the real move, not a data error: the token
> tracked the stock through a sharp Friday sell-off and Monday rebound. Over the weekend
> on Solana it rose +3.8% (T_S 134.72), the right direction but far short of the size.
> It is labelled Noise because its pools disagreed by more than 2%, so it
> doesn't count toward the Signal headline. All figures are CoinGecko token prices.

To run against live data instead, see *Setup* (CoinGecko paid API key and Postgres).

## How it works

- **Jobs** (`wws` CLI, run by GitHub Actions) fetch CoinGecko onchain pool data, store every
  raw response, and freeze forecasts in Neon Postgres.
- **Website** (Axum on Cloudflare Workers, Askama pages, hand-written SVG charts) reads
  the database. It never calls external APIs.

## Repo layout

| Crate | Path | Purpose |
|---|---|---|
| `wws-core` | `crates/core` | Market calendar, weekend windows (New York time), token price from candles, gap and skill math, trust gates. Pure, offline-tested. |
| `wws-ingest` | `crates/ingest` | CoinGecko client: raw response stored before parsing, paced under rate limits, retries with backoff |
| `wws-db` | `crates/db` | Postgres connection (rust-postgres + rustls) and migrations from `/migrations` |
| `wws-web` | `crates/web` | Website and JSON API |
| `wws-cli` | `crates/cli` | `wws migrate \| seed-registry \| backtest fetch\|run\|sweep\|record-fixture \| replay \| forecast \| score \| anchor \| thread` |

## Setup

```bash
cp .env.example .env   # fill in keys
cargo build
cargo test
cargo run -p wws-cli -- --help
cargo run -p wws-cli -- migrate        # create or upgrade the schema in DATABASE_URL
cargo run -p wws-cli -- seed-registry  # load data/xstocks.json into stocks and pools
```

Live check of the CoinGecko client (keeps responses in memory, writes nothing):

```bash
cargo run -p wws-ingest --example smoke
```

Database integration test (runs in a throwaway schema, needs `DATABASE_URL`):

```bash
cargo test -p wws-db --test schema -- --ignored
```

## Database

Tables (see `migrations/`): `stocks`, `pools`, `raw_responses`, `pool_snapshots`,
`weekends`, `forecasts`, `results`, `calls`, `pool_history` (how far each pool's
history is complete), `forecast_anchors` (one Solana memo per live weekend). Migration 0005 dropped the old equity
tables and columns and deleted the equity responses stored before v3 (N-9).

- **Live forecasts are immutable once published (N-1).** A trigger rejects updating,
  deleting or truncating them, and rejects a live forecast published at or after the
  Monday open it predicts.
- **Backtest forecasts** (`kind = 'backtest'`) are not frozen before the open and can be
  recomputed. The demo labels them "backtested".
- **`raw_responses` is append-only**, so every score traces back to the API responses
  behind it.
- **Migrations are forward-only.** Add a new numbered file and list it in
  `crates/db/src/migrate.rs`; editing an applied file is caught by its checksum.

Replay one weekend:

```bash
cargo run --release -p wws-cli -- replay --weekend 2026-11-27 --params-file params/backtest.json
```

## Website (Cloudflare Worker)

Needs Node (for `npx wrangler`) and a Cloudflare account.

```bash
cd crates/web
npx wrangler login
npx wrangler hyperdrive create wws-neon --connection-string="$DATABASE_URL"
# paste the returned id into wrangler.toml ([[hyperdrive]] id)

# local: Hyperdrive connects straight to Neon
CLOUDFLARE_HYPERDRIVE_LOCAL_CONNECTION_STRING_DB="$DATABASE_URL" npx wrangler dev
# deploy
npx wrangler deploy
```

Routes: `/` (latest weekend: Sunday Forecast, then Monday Scorecard once scored),
`/weekends/{friday_date}`, `/scorecard` (live and holdout first, tuning apart),
`/stocks/{symbol}` (one stock across every weekend), `/methodology`,
`/api/weekends/latest`, `/api/weekends/{friday_date}` and `/api/stocks/{symbol}` (JSON),
`/embed/weekends/{friday_date}.svg` and `/embed/stocks/{symbol}.svg` (standalone charts with
the CoinGecko attribution drawn in), `/healthz`, and `/_probe` (one row from Neon).
Pages and JSON may be cached for up to 2 minutes in the browser and 60 seconds in the
Worker, so a new forecast or score shows within a few minutes of the job writing it.

### Preview the website without wrangler

The same pages and JSON, served by plain Axum on <http://127.0.0.1:8787>:

```bash
cargo run -p wws-web --features preview --bin wws-preview               # crates/web/fixtures/preview.json
cargo run -p wws-web --features preview --bin wws-preview -- --database # reads Neon via DATABASE_URL
```

`fixtures/preview.json` holds the real 20 Nov replay and a copy of it marked as sample
data (shown with a banner, kept off the scorecard) for the unscored Sunday Forecast state.

## Method

Final parameters: `params/backtest.json` (committed in `146e96f` before the holdout ran).
`params/live.json` is the same plus the live-only depth floor.

- **Weekend window:** from the last close before the weekend (4 pm ET, or 1 pm
  on an early close; Thursday when Friday is a holiday) to the next open (9:30 am
  ET; Tuesday after a Monday holiday). Built in New York time, stored in UTC.
  The market calendar covers 2025–2027, hard-coded from NYSE's published schedule
  and pinned by unit tests.
- **Cutoff (Q-10):** Sunday 8 pm ET.
- **Token price (Q-11):** per pool, the volume-weighted average of the typical price
  ((high + low + close) / 3) over the hourly candles in the 3 hours up to the instant.
  Pools are combined by their 24-hour volume, up to the 3 deepest pools per stock plus
  the oldest. A pool with no candle in the last 6 hours gives no price. Never uses a
  candle that ends after the instant.
- **Math:** ĝ = T_S / T_F − 1 (the weekend move), g = T_M / T_F − 1 (where the
  token re-pegged). T_M (Q-24) is the token price at 11:00 am ET on the next session:
  the close of the 10:00–11:00 am candle, the first full hourly candle after the open.
  Skill = 1 − Σ|ĝ − g| / Σ|g| against the naive guess g = 0.
- **Near-zero gaps (Q-12):** |g| under 0.25% has no direction; it still counts
  for error and skill.
- **Trust gates:** a stock is labelled Noise if any of these fails, Signal otherwise:
  weekend volume at least $25k across its pools and at least 12 hours with swaps, both
  between Friday's close and the cutoff; pools within 2% of each other and a price no
  older than 3 hours, both at Friday's close and at the cutoff; and a weekend move |ĝ|
  of at most 50%. Live weekends add pool depth of at least $50k
  (`min_reserve`); depth can't be read for past weekends, so the backtest never checks
  it and it was not tuned.
- **Tuning and holdout:** parameters were chosen on the 51 weekends up to Fri 26 Jun
  2026 (the two launch weekends, 27 Jun and 3 Jul 2025, are excluded). Headline
  results come from the 22 holdout weekends, 1 Jul – 27 Nov 2026, run once with the
  committed parameters. Tuning results are labelled "in sample".
- **No equity prices shown:** no third-party equity price, or number derived from
  one, is stored for display, shown or published (N-9).

**Holdout result** (22 weekends):

| | Forecasts | Skill vs naive | Direction right |
|---|---|---|---|
| **All stocks** | **601** | **+0.093** | **63.2%** |
| Signal | 413 | +0.078 | 61.2% |
| Noise | 188 | +0.115 | 67.7% |

The weekend move beats the naive guess on unseen weekends. The trust label did not
help: on the holdout, Noise forecasts scored better than Signal ones, although the
gates separated them clearly on the tuning period (in sample). The site leads with all stocks and says so. The gates were not re-tuned
afterwards, because that would turn the holdout into tuning data.

## Backtest and replay

```bash
# 1. Bring stored pool candles up to date (incremental; every response is kept in
#    raw_responses). Deepest 3 pools per stock plus the oldest.
cargo run -p wws-cli -- backtest fetch                 # all 107 in-scope stocks
cargo run -p wws-cli -- backtest fetch --symbols NVDAX SPYX

# 2. Tuning period (to 26 Jun 2026). With no flags, this runs the committed parameters
#    (the flag defaults equal params/backtest.json). Every Q-10 to Q-12 and Q-24 choice
#    and trust floor is a flag (see --help); `sweep` compares many variants in one table.
cargo run -p wws-cli -- backtest run --period tuning
cargo run -p wws-cli -- backtest run --period tuning --pools median   # one variant to compare
cargo run -p wws-cli -- backtest sweep                                # many variants
cargo run -p wws-cli -- backtest run --period tuning --save-params params/backtest.json

# 3. Commit params/backtest.json, then run the holdout (1 Jul – 27 Nov 2026) once.
#    It reads only the committed file and records its commit in the report. It has
#    already run (4 Dec 2026, params 146e96f); a rerun needs --rerun-reason.
cargo run -p wws-cli -- backtest run --period holdout

# 4. One weekend, from stored data (pass the last session before the weekend).
cargo run -p wws-cli -- replay --weekend 2026-11-20 --params-file params/backtest.json

# 5. Or from a recorded file: no key, no database (see "Try it" above).
cargo run -p wws-cli -- replay --fixture data/replay/2026-11-20.json --params-file params/backtest.json

# Record a weekend's file (live calls; reads pools from Postgres, writes nothing to it).
cargo run -p wws-cli -- backtest record-fixture --weekend 2026-11-20 --out data/replay/2026-11-20.json
```

`backtest run` writes a JSON report to `reports/backtest/` (git-ignored); `--write`
also replaces that period's stored backtest rows. The holdout refuses to run if its
parameters file isn't committed, or if a holdout report already exists (unless
`--rerun-reason` is given, and the earlier result stays published).

The golden test (`crates/cli/tests/replay_golden.rs`) runs one recorded weekend of
CoinGecko pool candles (NVDAx and SPYx, 20–23 Nov 2026) through a mock server, and
again through the offline client `replay --fixture` uses. Both must match each other and
the stored snapshot exactly. If the method
changes on purpose, re-record with `wws backtest record-fixture --weekend <date>
--symbols ...` and review the diff with `cargo insta review`.

## Live weekend: forecast and score

```bash
cargo run --release -p wws-cli -- forecast             # current weekend: waits for the cutoff, then freezes
cargo run --release -p wws-cli -- forecast --dry-run --weekend 2026-11-27   # any weekend, writes nothing
cargo run --release -p wws-cli -- score                # every frozen forecast whose T_M time has passed
cargo run --release -p wws-cli -- anchor               # hash the latest live forecast and write it to Solana
cargo run --release -p wws-cli -- anchor --weekend 2026-12-04   # run again: check the memo onchain
cargo run --release -p wws-cli -- thread --weekend 2026-12-04   # print a draft X thread (nothing is posted)
```

- **`forecast`** (Sun 8 pm ET cutoff): waits until the cutoff hour's candle has closed
  (it waits up to 2 hours if started early), fetches the weekend's candles and each
  pool's current depth, applies the trust gates and publishes every stock's forecast in
  one transaction. A published weekend is never written again (N-1); a second run
  says so and writes nothing. It refuses after the Monday open.
- **`score`** (after 11:00 am ET on the next session): reads T_M from candles that start
  after the open, scores each frozen forecast against its stored T_F, and links each
  result to the raw responses behind T_M. A stock with no trade in the T_M candle stays
  unscored; it is never filled in.
- **Schedule** (`.github/workflows/forecast.yml`, `score.yml`): `forecast` Mon 00:45
  and 01:20 UTC (Sun 7:45 and 8:20 pm EST); `score` Mon 16:15 and 16:45 UTC (11:15 and
  11:45 am EST), plus Tue 16:15 UTC for Monday holidays. Both can be run by hand from the
  Actions tab (`workflow_dispatch`, with a dry-run option). If `params/live.json` is
  committed, `forecast` uses it; otherwise the defaults.
- **`anchor`** (runs after `forecast` in the same workflow): see *Solana usage*. It is
  skipped on dry runs and when the `SOLANA_RPC_URL` / `SOLANA_KEYPAIR` secrets are not
  set; if it fails, the forecast stands and the failure alert fires.

## Demo weekend rule

Fixed on 3 Dec 2026, before any result was known. The demo is the live weekend of
**Sat 12 – Sun 13 Dec 2026** (`friday_date` 2026-12-11): forecast frozen at the Sunday
cutoff, scored after Monday's open on Mon 14 Dec. If that weekend can't be frozen or
scored in time, the demo falls back to the 5–6 Dec live dry run (2026-12-04), and then
to the backtested weekend of Fri 20 Nov – Mon 23 Nov 2026, the most recent weekend as of
3 Dec with a full Friday and a regular Monday. Fallbacks follow this order regardless of
accuracy. Every weekend is shown on the scorecard; the demo weekend is only the one
walked through in the video.

The submission went in on 10 Dec, before the 12–13 Dec weekend, so the video uses the first
fallback: the 5–6 Dec live dry run. The 12–13 Dec weekend was then missed live: GitHub
started the forecast job about 14 hours late, after Monday's open, so it was not frozen.
A replay with the same code on pre-cutoff data is in the write-up, labelled as a replay.

## CoinGecko usage

CoinGecko is the only data source. Every price, forecast and score comes from CoinGecko
onchain data (GeckoTerminal pools on Solana), through the paid API
(`pro-api.coingecko.com/api/v3`, key in the `x-cg-pro-api-key` header, never in a URL).

| Endpoint | Used for | Called by |
|---|---|---|
| `/coins/markets?category=xstocks-ecosystem` | List every xStock | `scripts/data_checks/registry.py` |
| `/coins/{id}` | Each xStock's Solana mint | `scripts/data_checks/registry.py` |
| `/onchain/networks/solana/tokens/{mint}/pools` | Each token's pools, depth and age, giving `data/xstocks.json` | `scripts/data_checks/registry.py` |
| `/onchain/networks/solana/pools/{pool}/ohlcv/hour` | Hourly candles: **T_F** (Friday close), **T_S** (Sunday cutoff) and **T_M** (after Monday's open) all come from these | `backtest fetch`, `forecast`, `score`, `replay` |
| `/onchain/networks/solana/pools/{pool}` | Pool depth (`reserve_usd`) at the cutoff, a live-only trust gate | `forecast` |

How the calls are made:

- **Token-priced candles.** Each OHLCV call passes `token=<mint>`, because an xStock can
  be either side of a pool. Up to 1,000 candles per call, paging backwards with
  `before_timestamp`. Hours with no swaps are absent, and the engine treats them as
  such (staleness gates).
- **Every response is stored before it is parsed** (`raw_responses`, append-only).
  Every candle row keeps the id of the response it came from, so each published
  number links back to the API bytes behind it (N-1).
- **Paced and retried.** One call per 140 ms (under the plan's 500 a minute), with
  exponential backoff on 429 and 5xx that honours `Retry-After`.
- **Incremental.** `backtest fetch` records how far each pool's history is complete
  (`pool_history`) and resumes from there. The full history since the xStocks launch
  (27 Jun 2025) to the end of the holdout is about 450,000 hourly candles: 311 pools of
  107 stocks were fetched, and 294 pools (104 stocks) had trades to return.
- **Recorded for replay.** `data/replay/2026-11-20.json` holds one weekend's responses,
  so `wws replay --fixture` reproduces it with no key (see *Try it*).

The website never calls the API: it reads only what the jobs stored. Every page and
chart carries CoinGecko attribution, following CoinGecko's
[attribution guide](https://brand.coingecko.com/resources/attribution-guide).

## Solana usage

The product is about a gap only Solana has: US stocks stop trading on Friday at 4 pm
ET, but their xStocks tokens keep trading on Solana DEXes all weekend. Minting and
redeeming pause until Monday's open, so the weekend price is set by onchain trading
alone. Weekend Wall Street reads that price on Sunday night and forecasts where the
token re-pegs once arbitrage resumes.

- **Tokens.** `data/xstocks.json` lists 132 xStocks (Backed Finance) by Solana mint
  address. 107 are in scope: those whose stock is US-listed, so a Monday open exists.
- **Pools.** 938 Solana pools trade them, mostly against USDC and some against SOL,
  across Raydium (CLMM and standard), Orca, Pump.fun, Manifest, Meteora and Fluxbeam.
  Per stock, the jobs use the 3 deepest pools plus the oldest one (311 pools in all),
  and combine their prices (volume-weighted by default). Pools that disagree by more
  than a set amount fail a trust gate.
- **Prices are per token.** Every candle is requested for the xStock's own mint
  (`token=<mint>`), so a pool's price is the stock token's USD price whichever side
  of the pool it is on.
- **Each live forecast is anchored on Solana.** After the Sunday forecast is
  frozen, and before Monday's open, `wws anchor` writes its SHA-256 hash to Solana devnet in an SPL Memo
  transaction (program `MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr`), signed by a
  dedicated fee-payer wallet. The memo reads
  `Weekend Wall Street forecast <friday_date> wws-forecast-v1 sha256:<hash>`. Anyone can
  rebuild the hash from the site's JSON API and compare: the forecast can't have
  changed since the memo was written without the hash changing. Running `wws anchor --weekend X`
  again re-checks the memo onchain against the stored forecast. The transaction is
  built by hand (legacy message, ed25519 signature), not with the Solana SDK.
- **Hash recipe** (`wws-forecast-v1`): SHA-256 over

  ```text
  wws-forecast-v1
  weekend=<friday_date>
  cutoff_at=<YYYY-MM-DDTHH:MM:SSZ>
  <symbol>,<label>,<t_f>,<t_s>,<implied_gap>
  ```

  with one line per live forecast, sorted by symbol (byte order), every line ending in
  `\n`, and prices as the exact strings the API returns.
- **Read-side.** Forecasts and scores are computed off-chain. Market data reaches the
  project only through CoinGecko's onchain (GeckoTerminal) endpoints; see *CoinGecko
  usage*. The only onchain write is the memo above. Anchoring needs `SOLANA_RPC_URL` and
  `SOLANA_KEYPAIR` (or `SOLANA_KEYPAIR_PATH`); see `.env.example`.

## Tech stack

| Layer | What we use |
|---|---|
| **Language** | Rust (stable, edition 2021, MSRV 1.85), one Cargo workspace of 5 crates; `wasm32-unknown-unknown` target for the Worker |
| **Data source** | CoinGecko paid API (onchain / GeckoTerminal endpoints for Solana pools), the only source |
| **Blockchain data** | Solana: xStocks (Backed Finance) tokens and their DEX pools (Raydium, Orca, Pump.fun, Manifest, Meteora, Fluxbeam), read-only |
| **Jobs (CLI)** | `wws-cli`: `clap` (commands and flags), `tokio` (async runtime), `tracing` + `tracing-subscriber` (logs), `dotenvy` (`.env`), `anyhow` |
| **API client** | `reqwest` over `rustls`, with pacing and retry with backoff; `sha2` to fingerprint every stored response |
| **Math and time** | `rust_decimal` (exact decimal prices), `chrono` + `chrono-tz` (New York market calendar and weekend windows), `serde` / `serde_json` |
| **Database** | Neon (serverless Postgres 18), `tokio-postgres` + `tokio-postgres-rustls` (TLS via `webpki-roots`), forward-only SQL migrations in `/migrations` with checksums, triggers enforcing N-1 |
| **Website** | Cloudflare Workers (`worker` crate 0.9, built with `worker-build`, deployed with `wrangler`), `axum` 0.8 router, `askama` HTML templates, hand-written SVG charts, one plain CSS file; Cloudflare Hyperdrive to reach Neon |
| **Local preview** | Same `axum` app on native Tokio (`wws-preview`, feature `preview`), from a fixture or Neon |
| **Testing** | `cargo test`, `wiremock` (mock CoinGecko server), `insta` (golden snapshot of a replayed weekend), Neon integration test in a throwaway schema |
| **Automation** | GitHub Actions: `ci.yml` (rustfmt, clippy incl. the wasm build, tests, Neon test), `forecast.yml` and `score.yml` (scheduled live jobs, manual dry-run); secrets in GitHub encrypted secrets |
| **Data checks** | Python 3 standard library only (`scripts/data_checks/`): builds the xStocks registry `data/xstocks.json` |

## License

MIT
