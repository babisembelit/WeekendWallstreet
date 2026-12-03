# Step 8 data checks (3 Dec 2026)

Scripts: `scripts/data_checks/` (Python 3 stdlib only, run with `python3 -I`).
Raw responses and candle dumps go to `reports/data-checks/` (not committed).
The registry is committed at `data/xstocks.json`.

## F-1: xStocks registry

`python3 -I scripts/data_checks/registry.py`, then
`python3 -I scripts/data_checks/check_tickers.py reports/data-checks/massive_grouped_2026-12-02.json`.

- **Source:** CoinGecko category `xstocks-ecosystem` has 132 coins.
- **Mints:** `/coins/{id}` gives the Solana mint in `detail_platforms.solana`.
  - 108 coins have a Solana mint.
  - The other 24 are "Wrapped …" xStocks that live on other chains only.
- **Pools:** `/onchain/networks/solana/tokens/{mint}/pools` lists each mint's pools (first page, up to 20), sorted by reserve.
- **Tickers:** the US ticker is the symbol minus its trailing `X` (`NVDAX` → `NVDA`).
  - Checked against every US ticker in Massive's grouped daily bars for 2 Dec: 107 of 108 match.
  - The only miss is `SHEINX`: SHEIN isn't US-listed.
- **Scope:** 107 stocks are `in_scope`. 104 of them have at least one Solana pool.
- **Pool depth:** 22 stocks have a top pool holding at least $100k, and 48 have under $1k or no pool.

## Q-5: does the RWA list return Solana mints? **No.**

`/rwas/list` returns only `id`, `symbol`, `name` and `asset_type` for 1,911 assets. `/rwas/{id}` (checked with `nvidia`) adds images and a slug, but no mints.
Mapping by hand isn't needed, because the coin endpoint (F-1) has the mints.

## Q-2: how far back does hourly pool OHLCV go? **To pool creation.**

`python3 -I scripts/data_checks/ohlcv_depth.py` pages hourly candles backwards, 1,000 per call. For each stock it reads the top 3 pools by reserve plus the oldest pool.

- **Depth:** with the Analyst key, history reaches back to each pool's creation date.
  - The earliest candles are from 27 Jun 2025, the xStocks launch.
  - The longest histories cover 75 weekends, through 28 Nov 2026.
- **New pools:** many of today's largest pools were created in Feb–May 2026, so older weekends sit in older pools. The backtest has to read more than one pool per stock.
- **What counts as a weekend:** Fri 16:00 ET to Mon 09:30 ET, about 65 hours, ignoring holidays. "Hours" below means hourly candles with at least one swap; empty hours are skipped by default.

| Best pool covers | Stocks |
|---|---|
| 60 or more weekends | 22 |
| 40–59 | 8 |
| 20–39 | 17 |
| 10–19 | 25 |
| under 10 | 32 |

| Weekends and density (median swap-hours per weekend) | Stocks |
|---|---|
| ≥ 20 weekends and ≥ 12 h | 26 |
| ≥ 40 weekends and ≥ 24 h | 18 |
| ≥ 60 weekends and ≥ 48 h | 7 |

**Note:** this depth check asked for `token=base`, which is fine for counting candles. For prices, the clients ask for the stock's own mint (`token=<mint>`), because in some pools the xStock is the quote token (for example `SI / NVDAx`).

So a meaningful backtest covers about **20–26 stocks**. The rest have too few weekends, or trades too sparse, to score. The trust gates (Q-10 to Q-12) set the real cut.

Stocks with at least 20 weekends and a median of at least 12 swap-hours per weekend. Each row uses the pool with the most weekends:

| Symbol | First candle | Weekends | Median h/weekend | Pool reserve now | Pool |
|---|---|---|---|---|---|
| AAPLX | 2025-06-27 | 75 | 58 | $314,606 | AAPLx / USDC |
| TSLAX | 2025-06-29 | 75 | 46 | $355,447 | TSLAx / USDC |
| NVDAX | 2025-06-27 | 75 | 44 | $56,078 | NVDAx / USDC |
| SPYX | 2025-06-29 | 75 | 29 | $73,764 | SPYx / USDC |
| MSTRX | 2025-06-30 | 74 | 63 | $261,143 | MSTRx / USDC |
| CRCLX | 2025-06-30 | 74 | 61 | $343,271 | CRCLx / USDC |
| AMZNX | 2025-07-01 | 74 | 52 | $406,411 | AMZNx / USDC |
| QQQX | 2025-07-02 | 74 | 39 | $55,458 | QQQx / USDC |
| HOODX | 2025-07-03 | 74 | 27 | $910,945 | HOODx / USDC |
| GOOGLX | 2025-07-19 | 72 | 57 | $1,250,864 | GOOGLx / USDC |
| DFDVX | 2025-07-03 | 72 | 34 | $18,813 | DFDVx / SOL |
| COINX | 2025-07-12 | 69 | 59 | $93,847 | COINx / USDC |
| METAX | 2025-08-12 | 68 | 46 | $882,884 | METAx / USDC |
| MCDX | 2025-09-06 | 65 | 21 | $416,765 | MCDx / USDC |
| BRK.BX | 2025-09-11 | 64 | 30 | $43,979 | BRK.Bx / USDC |
| MSFTX | 2025-09-29 | 62 | 57 | $243,857 | MSFTx / USDC |
| UNHX | 2025-08-15 | 62 | 30 | $10,940 | UNHx / USDC |
| ORCLX | 2025-09-27 | 62 | 15 | $11,920 | ORCLx / USDC |
| KOX | 2025-10-01 | 60 | 16 | $83,983 | KOx / USDC |
| NFLXX | 2025-10-20 | 58 | 26 | $12,003 | NFLXx / USDC |
| XOMX | 2025-10-20 | 54 | 19 | $6,280 | XOMx / USDC |
| GLDX | 2025-11-25 | 53 | 31 | $80,393 | GLDx / USDC |
| STRCX | 2025-12-26 | 39 | 13 | $16 | STRCx / USDC |
| PLTRX | 2026-03-13 | 37 | 24 | $101,611 | PLTRx / USDC |
| AVGOX | 2026-05-01 | 31 | 29 | $294,019 | AVGOx / USDC |
| SPCXX | 2026-06-12 | 25 | 66 | $256,118 | SPCX / SPCXx |

## Q-7: is the Massive daily-bar open the official open? **Yes, matches Nasdaq.**

`python3 -I scripts/data_checks/q7_open_check.py` compares three sources for NVDA and TSLA (Nasdaq-listed), CRCL (NYSE) and SPY (NYSE Arca) on Mondays 16, 23 and 30 Nov 2026:

- the Massive `/v2/aggs` daily bar's `o`
- Massive `/v1/open-close`
- Nasdaq.com's published "Open"

All 12 rows agree to the cent.

**Caveat:** Nasdaq.com's "Open" may come from the same consolidated feed. This shows the sources agree; it is not an independent check of each exchange's opening auction.

**Superseded (3 Dec 2026):** Massive's free plan is personal, non-commercial use only, so its prices can't be shown on a public site. Monday is now scored on the token's own price after the open (T_M, from CoinGecko pool candles), and Massive is a local-only dev tool.
