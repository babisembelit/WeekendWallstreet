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
| `wws-core` | `crates/core` | Gap, skill and trust math; weekend windows. Pure, offline-tested. |
| `wws-ingest` | `crates/ingest` | CoinGecko and Massive clients |
| `wws-db` | `crates/db` | Schema and queries (`/migrations`) |
| `wws-web` | `crates/web` | Website and JSON API |
| `wws-cli` | `crates/cli` | `wws backtest \| forecast \| score \| replay` |

## Setup

```bash
cp .env.example .env   # fill in keys
cargo build
cargo test
cargo run -p wws-cli -- --help
```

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

## Demo weekend rule

_TBD (step 14): fixed before looking at results, e.g. "the most recent weekend in the backtest"._

## CoinGecko usage

_TBD._ Charts carry CoinGecko attribution.

## Solana usage

_TBD._

## License

MIT
