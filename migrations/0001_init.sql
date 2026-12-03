-- Weekend Wall Street: initial schema (step 9).
-- All timestamps are timestamptz in UTC (N-5). Prices are numeric, never float.
-- No schema qualifiers: the runner sets search_path, so tests can use a scratch schema.

-- 1. Registry of tokenized stocks (F-1). Seeded from data/xstocks.json.
create table stocks (
    id            serial primary key,
    symbol        text not null unique,            -- token symbol, e.g. NVDAX
    ticker        text not null,                   -- US equity ticker, e.g. NVDA
    name          text not null,
    issuer        text not null,
    coingecko_id  text unique,
    solana_mint   text unique,
    in_scope      boolean not null default false,  -- has a Solana mint and a US listing
    created_at    timestamptz not null default now()
);
create index stocks_ticker_idx on stocks (ticker);

-- 2. Solana pools per stock.
create table pools (
    id                 serial primary key,
    stock_id           integer not null references stocks (id),
    pool_address       text not null unique,
    name               text,
    dex                text,
    quote_token        text,
    pool_created_at    timestamptz,
    active             boolean not null default true
);
create index pools_stock_idx on pools (stock_id);

-- 3. Every API response, kept for audit and replay. Append-only (see trigger below).
create table raw_responses (
    id           bigserial primary key,
    source       text not null check (source in ('coingecko', 'massive', 'nasdaq', 'solana')),
    url          text not null,                    -- never contains an API key
    params       jsonb not null default '{}',
    status       integer not null,
    fetched_at   timestamptz not null default now(),
    body         text not null,
    body_sha256  text not null
);
create index raw_responses_lookup_idx on raw_responses (source, url, fetched_at desc);

-- 4. Hourly pool candles plus point-in-time depth. Which value inside the candle
--    the forecast uses is open (Q-11), so all four prices are kept.
create table pool_snapshots (
    id           bigserial primary key,
    pool_id      integer not null references pools (id),
    at           timestamptz not null,             -- candle start
    granularity  text not null default '1h' check (granularity in ('1h', '1d', 'point')),
    open_usd     numeric,
    high_usd     numeric,
    low_usd      numeric,
    close_usd    numeric,
    volume_usd   numeric,
    reserve_usd  numeric,                          -- only for 'point' snapshots
    trades       integer,                          -- nice to have (P-12)
    raw_id       bigint not null references raw_responses (id),
    unique (pool_id, granularity, at)
);

-- 5. Daily equity bars (Massive). Friday close and Monday open both come from here.
create table equity_bars (
    id            bigserial primary key,
    stock_id      integer not null references stocks (id),
    session_date  date not null,
    open          numeric not null,
    high          numeric,
    low           numeric,
    close         numeric not null,
    volume        numeric,
    raw_id        bigint not null references raw_responses (id),
    unique (stock_id, session_date)
);

-- 6. One row per weekend. Holidays and early closes live here (N-6).
create table weekends (
    id               serial primary key,
    friday_date      date not null unique,         -- last session before the weekend
    friday_close_at  timestamptz not null,         -- 16:00 ET, or 13:00 ET on an early close
    cutoff_at        timestamptz not null,         -- Sunday cutoff (Q-10)
    monday_session   date not null,                -- next session; Tuesday after a Monday holiday
    monday_open_at   timestamptz not null,         -- 09:30 ET on monday_session
    status           text not null default 'open' check (status in ('open', 'forecast', 'scored')),
    check (friday_close_at < cutoff_at and cutoff_at < monday_open_at)
);

-- 7. Forecasts. 'live' rows are frozen at the cutoff and immutable once published (N-1).
--    'backtest' rows are recomputed whenever the backtest reruns.
create table forecasts (
    id            bigserial primary key,
    weekend_id    integer not null references weekends (id),
    stock_id      integer not null references stocks (id),
    kind          text not null check (kind in ('live', 'backtest')),
    c_f           numeric,                         -- real Friday close
    t_f           numeric,                         -- token price at Friday close
    t_s           numeric,                         -- token price at Sunday cutoff
    implied_gap   numeric,                         -- ĝ = t_s / t_f - 1
    label         text not null check (label in ('signal', 'mixed', 'noise')),
    trust         jsonb not null default '{}',     -- gate inputs and outcomes
    inputs        jsonb not null default '{}',     -- pools, weights, candle choice
    raw_ids       bigint[] not null default '{}',  -- raw_responses behind this forecast
    published_at  timestamptz,
    created_at    timestamptz not null default now(),
    unique (weekend_id, stock_id, kind),
    check (kind = 'backtest' or published_at is not null)
);
create index forecasts_stock_idx on forecasts (stock_id);

-- 8. Scores, written after Monday's close.
create table results (
    id               bigserial primary key,
    forecast_id      bigint not null unique references forecasts (id),
    open_bar_id      bigint not null references equity_bars (id),  -- links to raw (N-1)
    actual_open      numeric not null,
    actual_gap       numeric not null,             -- g = actual_open / c_f - 1
    hit              boolean,                      -- null when the gap is near zero (Q-12)
    abs_error        numeric not null,             -- |ĝ - g|
    naive_abs_error  numeric not null,             -- |g|, the "opens at Friday close" baseline
    scored_at        timestamptz not null default now()
);

-- 9. Call Monday Blink (nice to have).
create table calls (
    id            bigserial primary key,
    weekend_id    integer not null references weekends (id),
    stock_id      integer not null references stocks (id),
    wallet        text not null,
    direction     text not null check (direction in ('up', 'down')),
    signature     text not null unique,
    created_at    timestamptz not null default now(),
    confirmed_at  timestamptz,
    unique (weekend_id, stock_id, wallet)
);

-- N-1: a published live forecast can't be changed or deleted, and must be
-- published before the Monday open it predicts.
create function forecasts_guard() returns trigger language plpgsql as $$
declare
    open_at timestamptz;
begin
    if tg_op in ('UPDATE', 'DELETE') and old.kind = 'live' and old.published_at is not null then
        raise exception 'forecast % is published and immutable (N-1)', old.id
            using errcode = 'integrity_constraint_violation';
    end if;
    if tg_op = 'DELETE' then
        return old;
    end if;
    if new.kind = 'live' then
        select monday_open_at into open_at from weekends where id = new.weekend_id;
        if new.published_at >= open_at then
            raise exception 'live forecast published at % is not before the Monday open %',
                new.published_at, open_at
                using errcode = 'check_violation';
        end if;
    end if;
    return new;
end;
$$;

create trigger forecasts_guard
    before insert or update or delete on forecasts
    for each row execute function forecasts_guard();

create function forecasts_no_truncate() returns trigger language plpgsql as $$
begin
    if exists (select 1 from forecasts where kind = 'live' and published_at is not null) then
        raise exception 'forecasts holds published live forecasts and cannot be truncated (N-1)'
            using errcode = 'integrity_constraint_violation';
    end if;
    return null;
end;
$$;

create trigger forecasts_no_truncate
    before truncate on forecasts
    for each statement execute function forecasts_no_truncate();

-- Raw responses are evidence: append-only.
create function raw_responses_append_only() returns trigger language plpgsql as $$
begin
    raise exception 'raw_responses is append-only'
        using errcode = 'integrity_constraint_violation';
end;
$$;

create trigger raw_responses_append_only
    before update or delete on raw_responses
    for each row execute function raw_responses_append_only();

create trigger raw_responses_no_truncate
    before truncate on raw_responses
    for each statement execute function raw_responses_append_only();
