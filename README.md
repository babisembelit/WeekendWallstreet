# Weekend Wall Street

Sunday forecasts of Monday's opening gap for US stocks, read from how their tokenized
versions (xStocks on Solana) trade over the weekend, then scored against the real
Monday open. Misses included.

> **Status:** MVP in progress for the Long Tail hackathon (submission 15 Dec 2026).
> The demo is a **backtested** weekend: backtest forecasts were not frozen before the
> open, so the immutability guarantee (N-1) applies only to live forecasts.

## How it works

- **Jobs** (`wws` CLI, run by GitHub Actions) fetch CoinGecko onchain pool data and
  Massive equity bars, store every raw response, and freeze forecasts in Neon Postgres.
- **Website** (Axum on Cloudflare Workers, Askama pages, `plotters` SVG charts) reads
  the database. It never calls external APIs.

## Repo layout

| Crate | Path | Purpose |
|---|---|---|
| `wws-core` | `crates/core` | Market calendar, weekend windows (New York time), token price from candles, gap and skill math, trust gates. Pure, offline-tested. |
| `wws-ingest` | `crates/ingest` | CoinGecko and Massive clients: raw response stored before parsing, paced under rate limits, retries with backoff |
| `wws-db` | `crates/db` | Postgres connection (rust-postgres + rustls) and migrations from `/migrations` |
| `wws-web` | `crates/web` | Website and JSON API |
| `wws-cli` | `crates/cli` | `wws migrate \| seed-registry \| check-calendar \| backtest fetch\|run\|record-fixture \| replay \| forecast \| score` |

## Setup

```bash
cp .env.example .env   # fill in keys
cargo build
cargo test
cargo run -p wws-cli -- --help
cargo run -p wws-cli -- migrate        # create or upgrade the schema in DATABASE_URL
cargo run -p wws-cli -- seed-registry  # load data/xstocks.json into stocks and pools
```

Live check of both API clients (keeps responses in memory, writes nothing):

```bash
cargo run -p wws-ingest --example smoke
```

Database integration test (runs in a throwaway schema, needs `DATABASE_URL`):

```bash
cargo test -p wws-db --test schema -- --ignored
```

## Database

Nine tables (see `migrations/0001_init.sql`): `stocks`, `pools`, `raw_responses`,
`pool_snapshots`, `equity_bars`, `weekends`, `forecasts`, `results`, `calls`.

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
cargo run --release -p wws-cli -- replay --weekend 2026-11-28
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

`/` shows one row read from the database; `/healthz` returns `ok`.

## Method (proposals until the backtest settles Q-10 to Q-12)

- **Weekend window:** from the last close before the weekend (4 pm ET, or 1 pm
  on an early close; Thursday when Friday is a holiday) to the next open (9:30 am
  ET; Tuesday after a Monday holiday). Built in New York time, stored in UTC.
  The market calendar covers 2025–2027; `wws check-calendar` compares it with
  the sessions Massive reports.
- **Cutoff (Q-10):** Sunday 8 pm ET.
- **Token price (Q-11):** close of the latest hourly candle that ended at or
  before the instant, volume-weighted across the stock's pools; a pool with no
  candle in the last 6 hours gives no price. Never uses a candle that ends after
  the instant.
- **Math:** ĝ = T_S / T_F − 1, implied open = C_F · (1 + ĝ), actual gap
  g = O_M / C_F − 1. Skill = 1 − Σ|ĝ − g| / Σ|g| against "opens at Friday's close".
- **Near-zero gaps (Q-12):** |g| under 0.1% has no direction; it still counts
  for error and skill.
- **Trust gates:** weekend volume, hours with swaps, pool depth (live only),
  disagreement between pools, staleness. Any failure labels the stock Noise.
  Floors are placeholders until the backtest sets them.

## Backtest and replay

```bash
# 1. Bring stored data up to date (incremental; every response is kept in raw_responses).
#    CoinGecko: deepest 3 pools per stock plus the oldest. Massive: about 13 s per ticker.
cargo run -p wws-cli -- backtest fetch                 # all 107 in-scope stocks
cargo run -p wws-cli -- backtest fetch --symbols NVDAX SPYX

# 2. Forecast and score every completed weekend since launch, from stored data only.
#    Every Q-10 to Q-12 choice and trust floor is a flag (see --help).
cargo run -p wws-cli -- backtest run --cutoff 18:00 --price vwap:3 --pools median
cargo run -p wws-cli -- backtest run --write           # also replace the stored backtest rows

# 3. One weekend, from stored data (pass the last session before the weekend).
cargo run -p wws-cli -- replay --weekend 2026-11-20
```

`backtest run` writes a JSON report to `reports/backtest/` (git-ignored).

The golden test (`crates/cli/tests/replay_golden.rs`) runs one recorded weekend
(NVDAx and SPYx, 20–23 Nov 2026) through a mock server. Its forecasts, labels and
scores must match the stored snapshot exactly. If the method changes on purpose,
re-record with `wws backtest record-fixture --weekend <date> --symbols ...`. Then
review the diff with `cargo insta review`.

## Demo weekend rule

_TBD (step 14): fixed before looking at results, e.g. "the most recent weekend in the backtest"._

## CoinGecko usage

_TBD._ Charts carry CoinGecko attribution.

## Solana usage

_TBD._

## License

MIT
