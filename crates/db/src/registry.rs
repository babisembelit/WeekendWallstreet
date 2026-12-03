//! Writes the xStocks registry (data/xstocks.json) into `stocks` and `pools`.
//!
//! Batched with `unnest` so a full seed is three statements, not one round trip
//! per row (Neon is far away from a laptop in WIB).

use tokio_postgres::Client;

use crate::Result;

#[derive(Debug, Clone)]
pub struct StockRow<'a> {
    pub symbol: &'a str,
    pub ticker: &'a str,
    pub name: &'a str,
    pub issuer: &'a str,
    pub coingecko_id: Option<&'a str>,
    pub solana_mint: Option<&'a str>,
    pub in_scope: bool,
}

#[derive(Debug, Clone)]
pub struct PoolRow<'a> {
    pub address: &'a str,
    pub name: Option<&'a str>,
    pub dex: Option<&'a str>,
    pub quote_token: Option<&'a str>,
    pub base_token: Option<&'a str>,
    /// Text so the registry's float survives exactly; cast in SQL.
    pub reserve_usd: Option<String>,
    /// RFC 3339 text; cast in SQL.
    pub created_at: Option<&'a str>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SeedReport {
    pub stocks: usize,
    pub pools: usize,
    /// Pools listed under more than one stock (e.g. an xStock/xStock pair):
    /// kept on the stock that registered them first.
    pub shared_pools_skipped: usize,
}

/// Upserts every stock and its pools in one transaction. Re-running is safe.
pub async fn seed_registry(
    client: &mut Client,
    stocks: &[(StockRow<'_>, Vec<PoolRow<'_>>)],
) -> Result<SeedReport> {
    let symbols: Vec<&str> = stocks.iter().map(|(s, _)| s.symbol).collect();
    let tickers: Vec<&str> = stocks.iter().map(|(s, _)| s.ticker).collect();
    let names: Vec<&str> = stocks.iter().map(|(s, _)| s.name).collect();
    let issuers: Vec<&str> = stocks.iter().map(|(s, _)| s.issuer).collect();
    let cg_ids: Vec<Option<&str>> = stocks.iter().map(|(s, _)| s.coingecko_id).collect();
    let mints: Vec<Option<&str>> = stocks.iter().map(|(s, _)| s.solana_mint).collect();
    let in_scope: Vec<bool> = stocks.iter().map(|(s, _)| s.in_scope).collect();

    // One row per (stock symbol, pool), first listing wins for shared pools.
    let mut seen = std::collections::HashSet::new();
    let mut shared = 0;
    let (mut p_sym, mut p_addr, mut p_name, mut p_dex, mut p_quote, mut p_created) =
        (vec![], vec![], vec![], vec![], vec![], vec![]);
    let (mut p_base, mut p_reserve) = (vec![], vec![]);
    for (s, pools) in stocks {
        for p in pools {
            if !seen.insert(p.address) {
                shared += 1;
                continue;
            }
            p_sym.push(s.symbol);
            p_addr.push(p.address);
            p_name.push(p.name);
            p_dex.push(p.dex);
            p_quote.push(p.quote_token);
            p_created.push(p.created_at);
            p_base.push(p.base_token);
            p_reserve.push(p.reserve_usd.as_deref());
        }
    }

    let tx = client.transaction().await?;
    let n_stocks = tx
        .execute(
            "insert into stocks (symbol, ticker, name, issuer, coingecko_id, solana_mint, in_scope)
             select * from unnest($1::text[], $2::text[], $3::text[], $4::text[],
                                  $5::text[], $6::text[], $7::bool[])
             on conflict (symbol) do update set
                 ticker = excluded.ticker, name = excluded.name, issuer = excluded.issuer,
                 coingecko_id = excluded.coingecko_id, solana_mint = excluded.solana_mint,
                 in_scope = excluded.in_scope",
            &[
                &symbols, &tickers, &names, &issuers, &cg_ids, &mints, &in_scope,
            ],
        )
        .await?;
    let n_pools = tx
        .execute(
            "insert into pools (stock_id, pool_address, name, dex, quote_token, pool_created_at,
                                base_token, reserve_usd)
             select s.id, p.addr, p.name, p.dex, p.quote, p.created::timestamptz,
                    p.base, p.reserve::numeric
             from unnest($1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[],
                         $7::text[], $8::text[])
                  as p(sym, addr, name, dex, quote, created, base, reserve)
             join stocks s on s.symbol = p.sym
             on conflict (pool_address) do update set
                 name = excluded.name, dex = excluded.dex,
                 quote_token = excluded.quote_token,
                 pool_created_at = excluded.pool_created_at,
                 base_token = excluded.base_token,
                 reserve_usd = excluded.reserve_usd
             where pools.stock_id = excluded.stock_id",
            &[
                &p_sym, &p_addr, &p_name, &p_dex, &p_quote, &p_created, &p_base, &p_reserve,
            ],
        )
        .await?;
    tx.commit().await?;

    Ok(SeedReport {
        stocks: n_stocks as usize,
        pools: n_pools as usize,
        shared_pools_skipped: shared + (p_addr.len() - n_pools as usize),
    })
}
