//! Implied Monday gap from the weekend token move, and the actual gap.

use rust_decimal::Decimal;

/// Relative move from `base` to `price`: (price - base) / base.
///
/// Returns `None` when `base` is zero.
pub fn relative_move(base: Decimal, price: Decimal) -> Option<Decimal> {
    if base.is_zero() {
        return None;
    }
    Some((price - base) / base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn relative_move_basic() {
        assert_eq!(relative_move(dec!(100), dec!(102)), Some(dec!(0.02)));
        assert_eq!(relative_move(dec!(0), dec!(1)), None);
    }
}
