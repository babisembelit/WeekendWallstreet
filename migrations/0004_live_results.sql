-- Live scoring: every result links to the raw responses behind T_M (N-1), and
-- a weekend can't be scored before its T_M time.
alter table results add column raw_ids bigint[] not null default '{}';
create index forecasts_live_idx on forecasts (weekend_id) where kind = 'live';
