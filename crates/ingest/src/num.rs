//! JSON numbers and numeric strings to `Decimal`.

use std::str::FromStr;

use rust_decimal::prelude::FromPrimitive;
use rust_decimal::Decimal;
use serde_json::Value;

/// Accepts a JSON number or a numeric string. Floats go through their shortest
/// round-trip text, so 0.1 becomes exactly 0.1, not its binary expansion.
pub(crate) fn decimal(v: &Value) -> Option<Decimal> {
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Some(Decimal::from(i));
            }
            let f = n.as_f64()?;
            Decimal::from_str(&f.to_string())
                .ok()
                .or_else(|| Decimal::from_f64(f))
        }
        Value::String(s) => Decimal::from_str(s)
            .ok()
            .or_else(|| Decimal::from_scientific(s).ok()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use serde_json::json;

    #[test]
    fn numbers_and_strings() {
        assert_eq!(decimal(&json!(0.1)), Some(dec!(0.1)));
        assert_eq!(decimal(&json!(152.55)), Some(dec!(152.55)));
        assert_eq!(decimal(&json!(42)), Some(dec!(42)));
        assert_eq!(decimal(&json!("2498386.123")), Some(dec!(2498386.123)));
        assert_eq!(decimal(&json!("1.5e-7")), Some(dec!(0.00000015)));
        assert_eq!(decimal(&json!(null)), None);
    }
}
