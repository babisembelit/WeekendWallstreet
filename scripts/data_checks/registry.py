"""F-1: build the xStocks registry: ticker, issuer, Solana mint and Solana pools.

Source: CoinGecko category `xstocks-ecosystem` -> /coins/{id} platforms.solana
-> /onchain/networks/solana/tokens/{mint}/pools. Writes data/xstocks.json.

Usage: python3 -I scripts/data_checks/registry.py
"""
import json
import sys
import time

sys.path.insert(0, str(__import__("pathlib").Path(__file__).parent))
import cg  # noqa: E402

OUT = cg.ROOT / "data" / "xstocks.json"


def main():
    coins = []
    page = 1
    while True:
        batch = cg.get("/coins/markets", {"vs_currency": "usd", "category": "xstocks-ecosystem",
                                          "per_page": 250, "page": page})
        coins += batch
        if len(batch) < 250:
            break
        page += 1
    print(f"xstocks-ecosystem coins: {len(coins)}", file=sys.stderr)

    stocks = []
    for c in coins:
        d = cg.get(f"/coins/{c['id']}", {"localization": "false", "tickers": "false", "market_data": "false",
                                         "community_data": "false", "developer_data": "false"})
        sol = (d.get("detail_platforms") or {}).get("solana") or {}
        mint = sol.get("contract_address")
        sym = d["symbol"].upper()
        entry = {
            "coingecko_id": c["id"],
            "symbol": sym,
            # xStocks append "X" to the US ticker (NVDAX -> NVDA). Checked once on 3 Dec 2026
            # (107 of 108 matched); see docs/data-checks.md.
            "equity_ticker": sym[:-1] if sym.endswith("X") else sym,
            "name": d["name"],
            "issuer": "Backed Finance (xStocks)",
            "solana_mint": mint,
            "solana_decimals": sol.get("decimal_place"),
            "market_cap_usd": c.get("market_cap"),
            "pools": [],
        }
        if mint:
            resp = cg.get(f"/onchain/networks/solana/tokens/{mint}/pools", {"page": 1})
            for p in resp.get("data", []):
                a = p["attributes"]
                rel = p.get("relationships", {})
                entry["pools"].append({
                    "address": a["address"],
                    "name": a["name"],
                    "dex": rel.get("dex", {}).get("data", {}).get("id"),
                    "base_token": rel.get("base_token", {}).get("data", {}).get("id"),
                    "quote_token": rel.get("quote_token", {}).get("data", {}).get("id"),
                    "reserve_usd": float(a.get("reserve_in_usd") or 0),
                    "volume_usd_24h": float((a.get("volume_usd") or {}).get("h24") or 0),
                    "pool_created_at": a.get("pool_created_at"),
                })
            entry["pools"].sort(key=lambda p: p["reserve_usd"], reverse=True)
        stocks.append(entry)
        print(f"{sym:8} mint={'yes' if mint else 'NO ':3} pools={len(entry['pools'])}", file=sys.stderr)

    OUT.parent.mkdir(exist_ok=True)
    OUT.write_text(json.dumps({
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "source": "CoinGecko category xstocks-ecosystem + /coins/{id} + onchain token pools",
        "stocks": stocks,
    }, indent=2) + "\n")
    print(f"wrote {OUT}", file=sys.stderr)


if __name__ == "__main__":
    main()
