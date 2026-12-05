# Submission package: Weekend Wall Street

Owner: MCP integration session (approved 4 Dec 2026); write-up (§1) and README owned by
the website session from 5 Dec. Deadline **15 Dec 2026, 23:59 UTC**
(16 Dec, 06:59 WIB). Track listing requires (P-7): live app link, public repo, README with
setup steps and `.env.example`, "How CoinGecko API is used" and "How Solana is used"
sections, 2 to 4 screenshots or GIFs, and a demo video of 3 minutes or less viewable by
link.

Placeholders in `{{double braces}}` are filled after the live weekends are scored
(dry run Mon 7 Dec, demo Mon 14 Dec).

---

## 1. Write-up (for the submission form)

### Name

Weekend Wall Street

### One-liner

Sunday-night forecasts of where each tokenized US stock on Solana re-pegs on Monday,
scored every week in public, misses included.

### The problem

US stock markets close for about 65 hours each weekend, from Friday 4 pm to Monday
9:30 am ET. xStocks, tokenized US stocks on Solana, keep trading all weekend on Solana
DEXes, but issuers pause minting and redeeming until Monday. Nothing ties the token to
the stock for those 65 hours, so a token can drift on a handful of trades. A trader who
sees a token 3% down on Sunday night can't tell whether that move will hold when the
market opens, or vanish as arbitrage pulls the token back to the stock.

### What it does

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

### Results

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
| 5–6 Dec (dry run) | {{n}} | {{skill}} | {{direction}} |
| 12–13 Dec (demo) | {{n}} | {{skill}} | {{direction}} |

### How it uses CoinGecko

CoinGecko is the only data source. All three prices behind every forecast and score
(T_F, T_S, T_M) come from CoinGecko's onchain OHLCV endpoint for Solana pools
(`/onchain/networks/solana/pools/{pool}/ohlcv/hour`), requested per token mint so the
price is the xStock's own whichever side of the pool it sits on. Pool discovery uses
`/onchain/networks/solana/tokens/{mint}/pools`, and live depth uses
`/onchain/networks/solana/pools/{pool}`. Every response is stored before it is parsed,
so each number on the site traces back to the API bytes behind it. About 450,000 hourly
candles were fetched for the backtest, from the 294 of 311 pools that had trades. Details: README, *CoinGecko usage*.

### How it uses Solana

The product exists because of a gap only Solana has: xStocks keep trading on Solana
DEXes (Raydium, Orca, Meteora, Pump.fun, Manifest, Fluxbeam) while the stock market and
minting are closed. That weekend onchain price is the signal, read through
CoinGecko's onchain data.

Each live forecast is also anchored on Solana: right after the Sunday cutoff, its
SHA-256 hash is written to Solana devnet in an SPL Memo transaction. Anyone can rebuild
the hash from the site's JSON API and check it against the memo, so the forecast
provably didn't change after it was frozen. Details and the hash recipe: README,
*Solana usage*.

### Known limits

- The trust label did not help on the holdout (see Results).
- Pool depth can't be read for past weekends, so the $50k depth gate applies to live
  weekends only and was never tuned.
- On a Friday ex-dividend date the token's multiplier steps at Sat 00:30 UTC, inside the
  weekend window. The effect is small and appears in both the forecast and the outcome.

### Verify it yourself

One command, no API key and no database:

```bash
cargo run --release -p wws-cli -- replay --fixture data/replay/2026-11-20.json --params-file params/backtest.json
```

It rebuilds a full holdout weekend (20–23 Nov 2026) from recorded CoinGecko responses,
through the same code the live jobs run: all 107 in-scope stocks are read, the 38 with
prices at the close and cutoff are forecast and scored (the same rows as the site), and
the rest are listed as skipped with the reason.

### Links

- Live app: https://app.weekendwallstreet.workers.dev
- Repo: https://github.com/babisembelit/WeekendWallstreet
- Demo video: {{video link}}

### What's next

- More live weekends: every Sunday forecast and Monday score is added to the track record
  automatically.
- A trust signal that works out of sample, for example from each stock's past hit rate,
  tested on new weekends only.
- Call Monday: free, wallet-signed up-or-down calls ranked against the model (a Solana
  Blink).

---

## 2. Demo video plan (3 minutes or less)

Record on **Mon 14 Dec**, after the demo weekend is scored (`score` runs about 11:15 am
ET = 23:15 WIB). If 12–13 Dec can't be frozen or scored, the fallback order is fixed: the
5–6 Dec dry run, then the backtested 20 Nov weekend (README, *Demo weekend rule*).
Upload unlisted (YouTube or Loom), check the link works logged out.

| Time | Show | Say (short) |
|---|---|---|
| 0:00–0:20 | Home page | The problem: US stocks close for 65 hours, xStocks keep trading on Solana, nothing holds the peg. |
| 0:20–0:50 | Demo weekend page, Sunday Forecast view (11 Dec) | Frozen Sun 13 Dec, 8 pm ET, before the open. Point at one big mover and its trust label. |
| 0:50–1:30 | Same page, Monday Scorecard view | Scored after Monday's open: which calls held, which missed. Read out the weekend's skill and direction. |
| 1:30–2:05 | Scorecard, holdout section | 601 forecasts on unseen weekends: +0.093 skill, 63.2% direction. Say plainly the trust label didn't help on the holdout. |
| 2:05–2:30 | Terminal: the replay command | Anyone can rebuild a weekend with no key and no database. |
| 2:30–2:50 | Methodology page, endpoints section | Every number is a CoinGecko onchain price; each one links to the raw response. |
| 2:50–3:00 | Home page with URL visible | Live link and repo. |

Before recording: browser at 1280 px wide, zoom 110–125% so numbers read on a phone,
notifications off, terminal font large, replay already built (`cargo build --release`)
so it runs instantly.

---

## 3. Screenshots (2 to 4)

Take on 14 Dec from the live site, after scoring. Save in `docs/screenshots/` and link
from the README.

1. Demo weekend page, Monday Scorecard view, with the forecast-vs-outcome chart.
2. Scorecard page, holdout section (all stocks first, then Signal and Noise).
3. Methodology page, the endpoints and formulas section.
4. Terminal running the offline replay command (optional).

---

## 4. Final README pass (14–15 Dec)

- [ ] Status note at the top: replace "MVP in progress" with what shipped.
- [ ] Add the live weekend results (dry run and demo) next to the holdout.
- [ ] Add a line that the replay defaults equal `params/backtest.json` (after phase 1 & 2
      pushes that change).
- [ ] Record a fixture for the demo weekend (`record-fixture --weekend 2026-12-11`), add it
      to the golden test, and mention it under *Try it*.
- [ ] Embed the 2 to 4 screenshots and the video link.
- [ ] "Method" heading still says "proposals until the backtest settles Q-10 to Q-12":
      replace with the final parameters.
- [ ] Builder Kit comparison: confirm against the recipe itself (Q-28) before the code
      freeze on Sat 12 Dec.
- [ ] Attribution: if the Builder Kit gives an exact required wording, use it.
- [ ] Fresh-clone check: clone into an empty folder, run the *Try it* command and
      `cargo test`, with no `.env`.
- [ ] Every link works logged out (app, repo, video).

## 5. Submit

- [ ] Fill the Superteam Earn form from section 1 before **15 Dec 23:59 UTC**. Aim for
      15 Dec 12:00 UTC to leave margin.
- [ ] Keep the app and the scheduled jobs running until results (22 Dec).
