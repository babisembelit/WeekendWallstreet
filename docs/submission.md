# Weekend Wall Street: hackathon write-up

Submitted to the Long Tail hackathon (CoinGecko × Superteam). Setup and full details are in the
[README](../README.md); screenshots are in [`docs/screenshots/`](screenshots/).

## Name

Weekend Wall Street

## One-liner

Sunday-night forecasts of where each tokenized US stock on Solana re-pegs on Monday,
scored every week in public, misses included.

## The problem

US stock markets close for about 65 hours each weekend, from Friday 4 pm to Monday
9:30 am ET. xStocks, tokenized US stocks on Solana, keep trading all weekend on Solana
DEXes, but issuers pause minting and redeeming until Monday. Nothing ties the token to
the stock for those 65 hours, so a token can drift on a handful of trades. A trader who
sees a token 3% down on Sunday night can't tell whether that move will hold when the
market opens, or vanish as arbitrage pulls the token back to the stock.

## What it does

Every Sunday at 8 pm ET, Weekend Wall Street reads each xStock's weekend move on Solana
and freezes a forecast of where the token will re-peg after Monday's open. On Monday it
scores every forecast against the token's own price after the open and adds it to a
public track record. Forecasts are frozen before the open: the database refuses any edit
after publishing, and every scored number traces back to the stored CoinGecko response
behind it.

- **Forecast (ĝ):** the token's move from Friday's close (T_F) to the Sunday cutoff (T_S).
- **Outcome (g):** the move from Friday's close to the token's price after Monday's open
  (T_M, 11 am ET).
- **Score:** right direction or not, and error compared with the naive guess that the
  token simply returns to its Friday price (g = 0). Skill = 1 − (forecast error ÷ naive
  error), so +0.10 means 10% less error than guessing "no move".
- **Trust label:** Signal or Noise, from gates on weekend volume, hours with trades,
  disagreement between pools, price staleness and the size of the move, plus pool depth
  ($50k) on live weekends only (depth can't be read for past weekends).

107 xStocks, 311 Solana pools, every weekend since the xStocks launch in June 2025.

## Results

Parameters were tuned on weekends up to 26 Jun 2026, committed to git, and then run once
on a holdout period they had never seen (1 Jul – 27 Nov 2026). The headline is the
holdout only:

| Holdout, 22 weekends | Forecasts | Skill vs "no move" | Direction right |
|---|---|---|---|
| **All stocks** | **601** | **+0.093** | **63.2%** |
| Signal | 413 | +0.078 | 61.2% |
| Noise | 188 | +0.115 | 67.7% |

The weekend move on Solana does carry information about Monday: on unseen weekends it
beats the naive guess on error and gets the direction right about 63% of the time.

The trust label did not pick out better forecasts on the holdout. On the tuning period
it separated them clearly, but on the holdout Noise forecasts scored better than Signal
ones. The site says so plainly and leads with all stocks. The gates were not re-tuned to
hide it, because that would turn the holdout into more tuning data. (Tuning-period
figures are in-sample and shown separately, labelled as such.)

**Live weekends** (forecast frozen before the open, scored after it):

| Weekend | Forecasts | Skill | Direction right |
|---|---|---|---|
| 5–6 Dec (dry run) | 39 (31 scored) | 0.00 | 43.3% (13 of 30) |
| 12–13 Dec (replay, not live) | 31 (all scored) | −0.17 (Signal +0.02) | 60.0% (15 of 25); Signal 72.2% (13 of 18) |

The 12–13 Dec weekend was not frozen live. GitHub started the Sunday forecast job about
14 hours late, after Monday's open, and the program refused to publish it (rule N-1), as
designed. The row above is a replay run on 15 Dec with the same code and parameters,
using only candles from before the Sunday cutoff, so it shows the model on that weekend
but is not a live result. The schedule now has backup runs every few hours until the
open, so one late start no longer misses a weekend.

## How it uses CoinGecko

CoinGecko is the only data source. All three prices behind every forecast and score
(T_F, T_S, T_M) come from CoinGecko's onchain OHLCV endpoint for Solana pools
(`/onchain/networks/solana/pools/{pool}/ohlcv/hour`), requested per token mint so the
price is the xStock's own whichever side of the pool it sits on. Pool discovery uses
`/onchain/networks/solana/tokens/{mint}/pools`, and live depth uses
`/onchain/networks/solana/pools/{pool}`. Every response is stored before it is parsed,
so each number on the site traces back to the API bytes behind it. About 450,000 hourly
candles were fetched for the backtest, from the 294 of 311 pools that had trades. Details: README, *CoinGecko usage*.

## How it uses Solana

The product exists because of a gap only Solana has: xStocks keep trading on Solana
DEXes (Raydium, Orca, Meteora, Pump.fun, Manifest, Fluxbeam) while the stock market and
minting are closed. That weekend onchain price is the signal, read through
CoinGecko's onchain data.

Each live forecast is also anchored on Solana: once frozen, and before Monday's open, its
SHA-256 hash is written to Solana devnet in an SPL Memo transaction. Anyone can rebuild
the hash from the site's JSON API and check it against the memo, so the forecast provably
hasn't changed since the memo was written, before Monday's open. Details and the hash
recipe: README, *Solana usage*.

## Known limits

- The trust label did not help on the holdout (see Results).
- Pool depth can't be read for past weekends, so the $50k depth gate applies to live
  weekends only and was never tuned.
- On a Friday ex-dividend date the token's multiplier steps at Sat 00:30 UTC, inside the
  weekend window. The effect is small and appears in both the forecast and the outcome.

## Verify it yourself

One command, no API key and no database:

```bash
cargo run --release -p wws-cli -- replay --fixture data/replay/2026-11-20.json --params-file params/backtest.json
```

It rebuilds a full holdout weekend (20–23 Nov 2026) from recorded CoinGecko responses,
through the same code the live jobs run: all 107 in-scope stocks are read, the 38 with
prices at the close and cutoff are forecast and scored (the same rows as the site), and
the rest are listed as skipped with the reason.

## Links

- Live app: https://app.weekendwallstreet.workers.dev
- Repo: https://github.com/babisembelit/WeekendWallstreet
- Demo video: https://youtu.be/imEsbQibftU

## What's next

- More live weekends: every Sunday forecast and Monday score is added to the track record
  automatically.
- A trust signal that works out of sample, for example from each stock's past hit rate,
  tested on new weekends only.
- Call Monday: free, wallet-signed up-or-down calls ranked against the model (a Solana
  Blink).
