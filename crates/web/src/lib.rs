//! Website. Runs on Cloudflare Workers (workers-rs) and reads Neon through
//! Hyperdrive; falls back to a plain Axum server on Render Free if the
//! Worker test (Q-23) fails. Read-only: never calls external APIs.

pub mod pages;

#[cfg(target_arch = "wasm32")]
mod worker_entry;
