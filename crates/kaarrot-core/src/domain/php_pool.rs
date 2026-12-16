use std::collections::BTreeMap;
use std::fmt;

use thiserror::Error;

pub const DEFAULT_MAX_CHILDREN: u32 = 16;

const MIN_MAX_CHILDREN: u32 = 1;

const MAX_MAX_CHILDREN: u32 = 1024;

const MAX_CHILDREN: &str = "max_children";

pub fn validate_name(name: &str) -> Result<(), PoolSettingError> {
    if name == MAX_CHILDREN {
        return Ok(());
    }
    Err(PoolSettingError::Name {
        reason: PoolNameErrorReason::Unknown,
    })
}

pub fn validate_value(value: &str) -> Result<u32, PoolSettingError> {
    let err = |reason| Err(PoolSettingError::Value { reason });
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return err(PoolValueErrorReason::Empty);
    }
    if !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return err(PoolValueErrorReason::NotANumber);
    }
    let Ok(parsed) = trimmed.parse::<u32>() else {
        return err(PoolValueErrorReason::OutOfRange);
    };
    if !(MIN_MAX_CHILDREN..=MAX_MAX_CHILDREN).contains(&parsed) {
        return err(PoolValueErrorReason::OutOfRange);
    }
    Ok(parsed)
}

#[must_use]
pub fn override_max_children(settings: Option<&BTreeMap<String, String>>) -> Option<u32> {
    settings?
        .get(MAX_CHILDREN)
        .and_then(|v| validate_value(v).ok())
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PoolSettingError {
    #[error("invalid FPM pool setting: {reason}")]
    Name {
        reason: PoolNameErrorReason,
    },
    #[error("invalid FPM pool setting value: {reason}")]
    Value {
        reason: PoolValueErrorReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PoolNameErrorReason {
    Unknown,
}

impl fmt::Display for PoolNameErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => write!(f, "the only pool setting is '{MAX_CHILDREN}'"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PoolValueErrorReason {
    Empty,
    NotANumber,
    OutOfRange,
}

impl fmt::Display for PoolValueErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("value must not be empty"),
            Self::NotANumber => f.write_str("value must be a whole number"),
            Self::OutOfRange => {
                write!(
                    f,
                    "value must be between {MIN_MAX_CHILDREN} and {MAX_MAX_CHILDREN}"
                )
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn only_max_children_is_accepted() {
        assert!(validate_name("max_children").is_ok());
        for name in [
            "",
            "max_child",
            "maxchildren",
            "pm.max_children",
            "start_servers",
            "max_requests",
            "Max_Children",
        ] {
            assert!(
                matches!(
                    validate_name(name),
                    Err(PoolSettingError::Name {
                        reason: PoolNameErrorReason::Unknown
                    })
                ),
                "{name:?}"
            );
        }
    }

    #[test]
    fn valid_values_parse() {
        let cases: &[(&str, u32)] = &[
            ("1", 1),
            ("16", 16),
            ("32", 32),
            ("1024", 1024),
            (" 64 ", 64),
            ("032", 32),
        ];
        for (value, want) in cases {
            assert_eq!(validate_value(value), Ok(*want), "{value:?}");
        }
    }

    #[test]
    fn invalid_values_are_rejected() {
        let cases: &[(&str, PoolValueErrorReason)] = &[
            ("", PoolValueErrorReason::Empty),
            ("   ", PoolValueErrorReason::Empty),
            ("abc", PoolValueErrorReason::NotANumber),
            ("-1", PoolValueErrorReason::NotANumber),
            ("+8", PoolValueErrorReason::NotANumber),
            ("16.5", PoolValueErrorReason::NotANumber),
            ("1 6", PoolValueErrorReason::NotANumber),
            ("0x10", PoolValueErrorReason::NotANumber),
            ("0", PoolValueErrorReason::OutOfRange),
            ("1025", PoolValueErrorReason::OutOfRange),
            ("99999999999999999999", PoolValueErrorReason::OutOfRange),
        ];
        for (value, want) in cases {
            assert!(
                matches!(validate_value(value), Err(PoolSettingError::Value { reason }) if reason == *want),
                "{value:?}"
            );
        }
    }

    #[test]
    fn override_is_read_only_when_present_and_valid() {
        assert_eq!(override_max_children(None), None);
        assert_eq!(override_max_children(Some(&BTreeMap::new())), None);

        let valid = BTreeMap::from([("max_children".to_owned(), "32".to_owned())]);
        assert_eq!(override_max_children(Some(&valid)), Some(32));

        for bad in ["0", "1025", "abc", ""] {
            let map = BTreeMap::from([("max_children".to_owned(), bad.to_owned())]);
            assert_eq!(override_max_children(Some(&map)), None, "{bad:?}");
        }

        let other = BTreeMap::from([("start_servers".to_owned(), "4".to_owned())]);
        assert_eq!(override_max_children(Some(&other)), None);
    }

    #[test]
    fn default_is_inside_the_accepted_range() {
        assert_eq!(validate_value(&DEFAULT_MAX_CHILDREN.to_string()), Ok(16));
    }

    #[test]
    fn error_display_non_empty() {
        assert!(!PoolNameErrorReason::Unknown.to_string().is_empty());
        for r in [
            PoolValueErrorReason::Empty,
            PoolValueErrorReason::NotANumber,
            PoolValueErrorReason::OutOfRange,
        ] {
            assert!(!r.to_string().is_empty());
        }
    }
}
