//! Trust gates that label each forecast (floors and thresholds set by the backtest, Q-10 to Q-12).

use serde::{Deserialize, Serialize};

/// The label shown next to a forecast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustLabel {
    Trusted,
    Thin,
    NoData,
}
