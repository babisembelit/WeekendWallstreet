-- How far each pool's hourly candles have been fetched with no gap from the
-- pool's start. Only `backtest fetch` moves it. Live jobs fetch just their
-- weekend and may skip ahead, so the newest stored candle can't say whether
-- older history is complete.
create table pool_history (
    pool_id integer primary key references pools (id),
    complete_to timestamptz not null
);
