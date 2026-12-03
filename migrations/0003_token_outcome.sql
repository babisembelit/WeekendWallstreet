-- v3: Monday is scored on the token's own price after the open (T_M), from
-- CoinGecko pool candles. No equity price is used or shown (N-9).

-- When T_M is read for each weekend (Q-24: 11:00 am ET on the next session).
alter table weekends add column t_m_at timestamptz;
alter table weekends add constraint weekends_t_m_after_open
    check (t_m_at is null or t_m_at > monday_open_at);

-- results: g = t_m / t_f - 1. The equity-open columns become optional and are
-- no longer written; every new row must carry t_m.
alter table results add column t_m numeric;
alter table results add column t_m_window text;   -- e.g. '1h candle ending 11:00 ET'
alter table results alter column open_bar_id drop not null;
alter table results alter column actual_open drop not null;
alter table results add constraint results_has_outcome
    check (t_m is not null or actual_open is not null);

comment on column forecasts.c_f is 'Retired in v3 (N-9): no longer written.';
comment on table equity_bars is
    'Retired in v3 (N-9, Q-26): local dev data only; never shown, never used for scoring.';
