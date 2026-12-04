//! Website. Runs on Cloudflare Workers (workers-rs) and reads Neon through
//! Hyperdrive. Read-only: never calls external APIs.
//!
//! `model`, `pages`, `fmt` and `chart` are platform-independent. `site` turns
//! loaded data into Axum responses for both the Worker (`worker_entry`) and the
//! native preview server (`src/bin/wws-preview.rs`, feature `preview`).

pub mod chart;
pub mod fmt;
pub mod model;
pub mod pages;
pub mod source;

#[cfg(any(target_arch = "wasm32", feature = "preview"))]
pub mod site;

#[cfg(target_arch = "wasm32")]
mod worker_entry;
