//! Weekend Wall Street core: calendar, weekend windows, token prices, the
//! forecast and scoring math, and trust gates.
//!
//! Everything here is pure: no network, no database, no clock reads.
//! Callers pass in prices and timestamps; tests run fully offline.
//! Open questions (Q-10 to Q-12) are parameters, not hard-coded choices.

pub mod calendar;
pub mod gap;
pub mod price;
pub mod split;
pub mod trust;
pub mod weekend;
