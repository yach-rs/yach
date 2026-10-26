use std::time::{SystemTime, UNIX_EPOCH};

use tyto::RetentionDuration;

pub(super) const EMAIL_DEFAULT_SECONDS: u64 = 31_557_600_000;
pub(super) const CHAT_DEFAULT_SECONDS: u64 = 86_400;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RetentionUnit {
    Seconds,
    Minutes,
    Hours,
    Days,
}

impl RetentionUnit {
    const fn seconds(self) -> u64 {
        match self {
            Self::Seconds => 1,
            Self::Minutes => 60,
            Self::Hours => 3_600,
            Self::Days => 86_400,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RetentionError {
    Invalid,
    Overflow,
    Expiry,
}

/// Converts positive user units and checks both storage and absolute expiry bounds.
pub(super) fn checked_retention(
    amount: u64,
    unit: RetentionUnit,
    now_seconds: i64,
) -> Result<RetentionDuration, RetentionError> {
    let seconds = amount
        .checked_mul(unit.seconds())
        .ok_or(RetentionError::Overflow)?;
    if seconds == 0 {
        return Err(RetentionError::Invalid);
    }
    let signed = i64::try_from(seconds).map_err(|_| RetentionError::Overflow)?;
    now_seconds
        .checked_add(signed)
        .ok_or(RetentionError::Expiry)?;
    Ok(RetentionDuration { seconds })
}

pub(super) fn current_unix_seconds() -> Result<i64, RetentionError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| RetentionError::Expiry)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| RetentionError::Expiry)
}

/// Validates an editor value against the current owner clock and returns Tyto's constructible value.
pub(super) fn checked_retention_now(amount: u64, unit: RetentionUnit) -> Result<RetentionDuration, RetentionError> {
    checked_retention(amount, unit, current_unix_seconds()?)
}

/// Retention form value shared by connection creation and editing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RetentionInput {
    pub amount: u64,
    pub unit: RetentionUnit,
}

impl RetentionInput {
    /// Validates a completed form value against the owner clock before persistence.
    pub(super) fn validate(self) -> Result<RetentionDuration, RetentionError> {
        checked_retention_now(self.amount, self.unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retention_requires_positive_checked_duration_and_expiry() {
        assert_eq!(
            checked_retention(0, RetentionUnit::Days, 0),
            Err(RetentionError::Invalid)
        );
        assert_eq!(
            checked_retention(u64::MAX, RetentionUnit::Days, 0),
            Err(RetentionError::Overflow)
        );
        assert_eq!(
            checked_retention(i64::MAX as u64 + 1, RetentionUnit::Seconds, 0),
            Err(RetentionError::Overflow)
        );
        assert_eq!(
            checked_retention(1, RetentionUnit::Days, i64::MAX),
            Err(RetentionError::Expiry)
        );
        assert_eq!(
            checked_retention(2, RetentionUnit::Days, 0)
                .unwrap()
                .seconds,
            172_800
        );
    }

    #[test]
    fn defaults_match_connection_type_policy() {
        assert_eq!(CHAT_DEFAULT_SECONDS, 86_400);
        // The approximate millennium uses a 365.25-day Julian year.
        assert_eq!(EMAIL_DEFAULT_SECONDS, 1_000 * 31_557_600);
    }

    #[test]
    fn negative_current_time_is_accepted_and_expiry_overflow_is_rejected() {
        assert_eq!(
            checked_retention(1, RetentionUnit::Seconds, -1)
                .unwrap()
                .seconds,
            1
        );
        assert_eq!(
            checked_retention(1, RetentionUnit::Seconds, i64::MAX),
            Err(RetentionError::Expiry)
        );
    }
}
