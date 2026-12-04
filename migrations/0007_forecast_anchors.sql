-- P-13: each weekend's frozen live forecast, hashed and written to Solana in
-- an SPL Memo transaction, so anyone can check it was not changed after the
-- cutoff. One anchor per weekend; never updated.
create table forecast_anchors (
    weekend_id   integer primary key references weekends (id),
    scheme       text not null,                  -- hash recipe, e.g. wws-forecast-v1
    hash         text not null check (hash ~ '^[0-9a-f]{64}$'),  -- SHA-256, hex
    memo         text not null,                  -- the exact memo text sent
    cluster      text not null check (cluster in ('mainnet-beta', 'devnet', 'testnet')),
    signature    text not null unique,           -- Solana transaction signature
    payer        text not null,                  -- fee payer public key
    anchored_at  timestamptz not null default now()
);
