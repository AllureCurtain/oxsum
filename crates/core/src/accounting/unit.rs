//! Exact conversion between customer minor units and Cala's Decimal values.

use cala_ledger::Currency;
use rust_decimal::Decimal;

use crate::error::WalletError;

/// This engine unit already represents one minor unit; no scaling is applied.
pub(crate) const UNIT: Currency = Currency::OXSUM_CREDIT_MINOR;

pub(crate) fn to_decimal(minor: i64) -> Decimal {
    Decimal::from(minor)
}

pub(crate) fn from_decimal(amount: Decimal) -> Result<i64, WalletError> {
    // Normalize trailing zeroes but never truncate a fractional magnitude.
    let normalized = amount.normalize();
    if normalized.scale() != 0 {
        return Err(WalletError::InvalidInput(
            "fractional credit minor units".into(),
        ));
    }
    i64::try_from(normalized.mantissa())
        .map_err(|_| WalletError::InvalidInput("credit minor units overflow".into()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn integer_boundaries_are_exact_and_fractional_values_fail() {
        for value in [i64::MIN, -1, 0, 1, 1_000_000, i64::MAX] {
            let amount = to_decimal(value);
            assert_eq!(amount.scale(), 0);
            assert_eq!(from_decimal(amount).unwrap(), value);
        }
        assert_eq!(from_decimal(Decimal::new(100, 2)).unwrap(), 1);
        assert!(from_decimal(Decimal::new(1, 1)).is_err());
        assert!(from_decimal(Decimal::new(-1, 1)).is_err());
        assert!(from_decimal(Decimal::from(i64::MAX) + Decimal::ONE).is_err());
        assert!(from_decimal(Decimal::from(i64::MIN) - Decimal::ONE).is_err());
    }

    #[test]
    fn credits_are_a_distinct_static_currency() {
        assert_eq!(UNIT.code(), "OXSUM_CREDIT_MINOR");
        assert_eq!(UNIT, "OXSUM_CREDIT_MINOR".parse().unwrap());
        assert_ne!(UNIT, Currency::USD);
        assert_ne!(UNIT, Currency::BTC);
        assert_ne!(UNIT, "XTS".parse().unwrap());
        assert!("oxsum_credit_minor".parse::<Currency>().is_err());
        let json = serde_json::to_string(&UNIT).unwrap();
        assert_eq!(json, "\"OXSUM_CREDIT_MINOR\"");
        assert_eq!(serde_json::from_str::<Currency>(&json).unwrap(), UNIT);
    }
}
