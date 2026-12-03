"""Tiny CoinGecko Pro client for the step 8 data checks (stdlib only).

Every response body is saved under reports/data-checks/raw/ before parsing,
matching the TDD rule that raw responses are kept. Retries with backoff on 429.
"""
import hashlib
import json
import os
import pathlib
import socket
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
RAW = ROOT / "reports" / "data-checks" / "raw"
BASE = "https://pro-api.coingecko.com/api/v3"
MIN_INTERVAL = 0.15  # Analyst plan: 500 calls/min


def load_env():
    env = ROOT / ".env"
    if env.exists():
        for line in env.read_text().splitlines():
            line = line.strip()
            if line and not line.startswith("#") and "=" in line:
                k, v = line.split("=", 1)
                os.environ.setdefault(k.strip(), v.strip())


load_env()
_last = 0.0


def get(path, params=None, tries=6):
    global _last
    key = os.environ["COINGECKO_API_KEY"]
    url = f"{BASE}{path}"
    if params:
        url += "?" + urllib.parse.urlencode(params)
    for attempt in range(tries):
        wait = MIN_INTERVAL - (time.monotonic() - _last)
        if wait > 0:
            time.sleep(wait)
        _last = time.monotonic()
        req = urllib.request.Request(url, headers={"x-cg-pro-api-key": key, "accept": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                body = r.read()
        except urllib.error.HTTPError as e:
            if e.code in (429, 500, 502, 503, 504) and attempt < tries - 1:
                time.sleep(2 ** attempt)
                continue
            raise
        except (urllib.error.URLError, socket.timeout, ConnectionError, TimeoutError):
            if attempt < tries - 1:
                time.sleep(2 ** attempt)
                continue
            raise
        RAW.mkdir(parents=True, exist_ok=True)
        name = hashlib.sha1(url.encode()).hexdigest()[:16]
        (RAW / f"{name}.json").write_bytes(body)
        with open(RAW / "index.tsv", "a") as idx:
            idx.write(f"{time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())}\t{name}\t{url}\n")
        return json.loads(body)
    raise RuntimeError(f"gave up on {url}")
