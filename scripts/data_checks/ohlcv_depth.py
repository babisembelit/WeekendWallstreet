"""Q-2: how far back do the xStocks Solana pools have hourly OHLCV?

For each in-scope stock, pages hourly candles backwards (1,000 per call) for its
top pools by reserve plus its oldest pool, until a page comes back empty.
Writes reports/data-checks/ohlcv_depth.json and prints a summary.

Usage: python3 -I scripts/data_checks/ohlcv_depth.py [--top N] [SYMBOL ...]
"""
import argparse
import datetime as dt
import json
import sys
from zoneinfo import ZoneInfo

sys.path.insert(0, str(__import__("pathlib").Path(__file__).parent))
import cg  # noqa: E402

NY = ZoneInfo("America/New_York")
OUT = cg.ROOT / "reports" / "data-checks" / "ohlcv_depth.json"
CANDLES = cg.ROOT / "reports" / "data-checks" / "ohlcv"


def page_pool(pool):
    """All hourly candles for a pool, newest first, as [ts, o, h, l, c, v]."""
    out, before = [], None
    while True:
        params = {"aggregate": 1, "limit": 1000, "currency": "usd", "token": "base"}
        if before:
            params["before_timestamp"] = before
        resp = cg.get(f"/onchain/networks/solana/pools/{pool}/ohlcv/hour", params)
        rows = resp.get("data", {}).get("attributes", {}).get("ohlcv_list", [])
        if not rows:
            return out
        out += rows
        oldest = min(r[0] for r in rows)
        if before is not None and oldest >= before:
            return out
        before = oldest
        if len(rows) < 1000:
            # one more call confirms there is nothing older
            continue


def weekend_key(ts):
    """Friday date (NY) of the closed-market weekend containing ts, else None.

    Weekend = Fri 16:00 ET to Mon 09:30 ET (holidays ignored in this rough check).
    """
    t = dt.datetime.fromtimestamp(ts, dt.timezone.utc).astimezone(NY)
    wd, hm = t.weekday(), (t.hour, t.minute)
    if wd == 4 and hm >= (16, 0):
        fri = t.date()
    elif wd in (5, 6):
        fri = t.date() - dt.timedelta(days=wd - 4)
    elif wd == 0 and hm < (9, 30):
        fri = t.date() - dt.timedelta(days=3)
    else:
        return None
    return fri.isoformat()


def iso(ts):
    return dt.datetime.fromtimestamp(ts, dt.timezone.utc).strftime("%Y-%m-%d %H:%M")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--top", type=int, default=3, help="top pools by reserve per stock")
    ap.add_argument("symbols", nargs="*")
    args = ap.parse_args()

    reg = json.loads((cg.ROOT / "data" / "xstocks.json").read_text())
    stocks = [s for s in reg["stocks"] if s.get("in_scope") and s["pools"]]
    if args.symbols:
        stocks = [s for s in stocks if s["symbol"] in {x.upper() for x in args.symbols}]

    CANDLES.mkdir(parents=True, exist_ok=True)
    results = []
    for s in stocks:
        chosen = s["pools"][: args.top]
        oldest = min(s["pools"], key=lambda p: p["pool_created_at"] or "9999")
        if oldest not in chosen:
            chosen = chosen + [oldest]
        pools = []
        for p in chosen:
            cached = CANDLES / f"{p['address']}.json"
            if cached.exists():  # resume: reuse candles fetched by an earlier run
                rows = json.loads(cached.read_text())
            else:
                rows = page_pool(p["address"])
                cached.write_text(json.dumps(rows))
            weekends = {}
            for r in rows:
                k = weekend_key(r[0])
                if k:
                    weekends[k] = weekends.get(k, 0) + 1
            pools.append({
                "address": p["address"], "name": p["name"], "dex": p["dex"],
                "reserve_usd": p["reserve_usd"], "pool_created_at": p["pool_created_at"],
                "candles": len(rows),
                "first": iso(min(r[0] for r in rows)) if rows else None,
                "last": iso(max(r[0] for r in rows)) if rows else None,
                "weekends_with_candles": len(weekends),
                "median_weekend_hours": sorted(weekends.values())[len(weekends) // 2] if weekends else 0,
            })
        firsts = [p["first"] for p in pools if p["first"]]
        res = {"symbol": s["symbol"], "earliest_candle": min(firsts) if firsts else None, "pools": pools}
        results.append(res)
        best = max(pools, key=lambda p: p["weekends_with_candles"])
        print(f"{s['symbol']:8} earliest={res['earliest_candle']}  best pool: {best['weekends_with_candles']} weekends, "
              f"median {best['median_weekend_hours']} h/weekend ({best['name'][:24]})", file=sys.stderr, flush=True)

    OUT.write_text(json.dumps({"generated_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
                               "top_pools": args.top, "stocks": results}, indent=2) + "\n")
    print(f"wrote {OUT}", file=sys.stderr)


if __name__ == "__main__":
    main()
