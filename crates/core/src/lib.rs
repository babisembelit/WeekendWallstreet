//! Weekend Wall Street core: the forecast, gap, skill and trust math.
//!
//! Everything here is pure: no network, no database, no clock reads.
//! Callers pass in prices and timestamps; tests run fully offline.

pub mod gap;
pub mod trust;
pub mod weekend;
