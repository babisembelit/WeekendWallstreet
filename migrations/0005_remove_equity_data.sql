-- Q-26 / N-9: Massive is removed from the project. No equity price is fetched,
-- stored or shown; every outcome is the token's own post-open price (T_M).

-- 1. Results: drop the equity-open columns. A result from before v3 that has
--    no T_M can't be shown, so it goes first; every result now needs T_M.
delete from results where t_m is null;
alter table results drop constraint results_has_outcome;
alter table results drop column open_bar_id;
alter table results drop column actual_open;
alter table results alter column t_m set not null;
comment on column results.actual_gap is 'g = t_m / t_f - 1';

-- 2. Forecasts: the real Friday close is no longer part of the math.
alter table forecasts drop column c_f;

-- 3. Equity bars.
drop table equity_bars;

-- 4. Stored Massive and Nasdaq responses. raw_responses is append-only, so its
--    guard is lifted for this one delete, inside this migration's transaction.
alter table raw_responses disable trigger raw_responses_append_only;
delete from raw_responses where source in ('massive', 'nasdaq');
alter table raw_responses enable trigger raw_responses_append_only;

alter table raw_responses drop constraint raw_responses_source_check;
alter table raw_responses add constraint raw_responses_source_check
    check (source in ('coingecko', 'solana'));
