"""Q-7: is Massive's daily-bar open the official Monday open?

Compares, per ticker and Monday:
  agg_open   Massive /v2/aggs daily bar "o" (what the score job would use)
  oc_open    Massive /v1/open-close "open"
  nasdaq     Nasdaq.com historical quote "Open"
Free plan is 5 calls/min, so Massive calls are spaced 13 s apart.

Usage: python3 -I scripts/data_checks/q7_open_check.py
"""
import datetime as dt
import json
import os
import pathlib
import sys
import time
import urllib.request

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import cg  # noqa: E402  (loads .env)

TICKERS = ["NVDA", "TSLA", "CRCL", "SPY"]
MONDAYS = ["2026-11-16", "2026-11-23", "2026-11-30"]
RAW = cg.ROOT / "reports" / "data-checks" / "raw"
_last = 0.0


def fetch(url, headers, tag):
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=30) as r:
        body = r.read()
    RAW.mkdir(parents=True, exist_ok=True)
    (RAW / f"{tag}.json").write_bytes(body)
    return json.loads(body)


def massive(path, tag):
    global _last
    wait = 13 - (time.monotonic() - _last)
    if wait > 0:
        time.sleep(wait)
    _last = time.monotonic()
    return fetch(f"https://api.massive.com{path}",
                 {"Authorization": f"Bearer {os.environ['MASSIVE_API_KEY']}"}, tag)


def main():
    rows = []
    for t in TICKERS:
        agg = massive(f"/v2/aggs/ticker/{t}/range/1/day/{MONDAYS[0]}/{MONDAYS[-1]}?adjusted=false&sort=asc",
                      f"massive_aggs_{t}")
        by_day = {}
        for b in agg.get("results", []):
            # bar timestamp is 00:00 New York time of the session day
            d = dt.datetime.fromtimestamp(b["t"] / 1000, dt.timezone(dt.timedelta(hours=-5))).date().isoformat()
            by_day[d] = b["o"]
        nq = fetch(f"https://api.nasdaq.com/api/quote/{t}/historical?assetclass={'etf' if t == 'SPY' else 'stocks'}"
                   f"&fromdate={MONDAYS[0]}&todate={MONDAYS[-1]}&limit=20",
                   {"User-Agent": "Mozilla/5.0", "Accept": "application/json"}, f"nasdaq_hist_{t}")
        nq_open = {}
        for r in ((nq.get("data") or {}).get("tradesTable") or {}).get("rows") or []:
            m, d, y = r["date"].split("/")
            nq_open[f"{y}-{m}-{d}"] = float(r["open"].replace("$", "").replace(",", ""))
        for day in MONDAYS:
            oc = massive(f"/v1/open-close/{t}/{day}?adjusted=false", f"massive_oc_{t}_{day}")
            row = {"ticker": t, "monday": day, "agg_open": by_day.get(day),
                   "oc_open": oc.get("open"), "nasdaq_open": nq_open.get(day)}
            rows.append(row)
            print(json.dumps(row), flush=True)
    out = cg.ROOT / "reports" / "data-checks" / "q7_open_check.json"
    out.write_text(json.dumps(rows, indent=2) + "\n")
    print(f"wrote {out}", file=sys.stderr)


if __name__ == "__main__":
    main()
