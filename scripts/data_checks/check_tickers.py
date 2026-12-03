"""Mark which registry tickers exist as US-listed stocks, using one Massive grouped-daily file.

Usage: python3 -I scripts/data_checks/check_tickers.py reports/data-checks/massive_grouped_<date>.json
"""
import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
reg_path = ROOT / "data" / "xstocks.json"
grouped = json.loads(pathlib.Path(sys.argv[1]).read_text())
tickers = {r["T"] for r in grouped.get("results", [])}
reg = json.loads(reg_path.read_text())
for s in reg["stocks"]:
    s["us_listed"] = s["equity_ticker"] in tickers
    s["in_scope"] = bool(s["solana_mint"]) and s["us_listed"]
reg["us_listed_checked_against"] = pathlib.Path(sys.argv[1]).name
reg_path.write_text(json.dumps(reg, indent=2) + "\n")
print(f"in scope: {sum(s['in_scope'] for s in reg['stocks'])} of {len(reg['stocks'])}")
