-- Pool reserve at registry time (used to pick each stock's deepest pools) and
-- which side of the pool the stock's token is on.
alter table pools add column reserve_usd numeric;
alter table pools add column base_token text;

-- Backtest reads candles by pool and time range.
create index pool_snapshots_pool_at_idx on pool_snapshots (pool_id, at);
