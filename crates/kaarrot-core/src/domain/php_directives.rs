use std::collections::BTreeMap;
use std::fmt;

use thiserror::Error;

use super::php_settings;

const MAX_NAME_LEN: usize = 128;

const MAX_VALUE_LEN: usize = 256;

const RESERVED: &[(&str, &str)] = &[
    (
        "extension",
        "extensions are managed with `kaarrot php ext` (or the GUI extensions panel)",
    ),
    (
        "zend_extension",
        "extensions are managed with `kaarrot php ext` (or the GUI extensions panel)",
    ),
    ("openssl.cafile", "Kaarrot manages the CA bundle for this"),
    ("curl.cainfo", "Kaarrot manages the CA bundle for this"),
];

#[must_use]
pub fn reserved(name: &str) -> Option<&'static str> {
    if php_settings::is_supported(name) {
        return Some("this setting is managed with `kaarrot php set` (add --only <version> for a per-version value)");
    }
    if name.starts_with("pm.") {
        return Some(
            "FPM pool settings are managed with `kaarrot php pool` (or the GUI pool-size control)",
        );
    }
    RESERVED
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, hint)| *hint)
}

pub fn validate_name(name: &str) -> Result<(), DirectiveError> {
    let err = |reason| Err(DirectiveError::Name { reason });
    let Some(first) = name.chars().next() else {
        return err(DirectiveNameErrorReason::Empty);
    };
    if name.len() > MAX_NAME_LEN {
        return err(DirectiveNameErrorReason::TooLong);
    }
    if !(first.is_ascii_alphabetic() || first == '_') {
        return err(DirectiveNameErrorReason::IllegalStart);
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return err(DirectiveNameErrorReason::IllegalCharacter);
    }
    Ok(())
}

pub fn validate_value(value: &str) -> Result<(), DirectiveError> {
    use php_settings::ValueErrorReason;
    let err = |reason| Err(DirectiveError::Value { reason });
    if value.is_empty() || value.chars().all(char::is_whitespace) {
        return err(ValueErrorReason::Empty);
    }
    if value.len() > MAX_VALUE_LEN {
        return err(ValueErrorReason::TooLong);
    }
    if value
        .chars()
        .any(|c| c.is_control() || matches!(c, '[' | ']' | '=' | ';' | '#'))
    {
        return err(ValueErrorReason::IllegalCharacter);
    }
    Ok(())
}

#[must_use]
pub fn render_ini_lines(directives: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for (name, value) in directives {
        if validate_name(name).is_err()
            || validate_value(value).is_err()
            || reserved(name).is_some()
        {
            continue;
        }
        out.push_str(name);
        out.push_str(" = ");
        out.push_str(value.trim());
        out.push('\n');
    }
    out
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DirectiveError {
    #[error("invalid ini directive name: {reason}")]
    Name {
        reason: DirectiveNameErrorReason,
    },
    #[error("invalid ini directive value: {reason}")]
    Value {
        reason: php_settings::ValueErrorReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DirectiveNameErrorReason {
    Empty,
    TooLong,
    IllegalStart,
    IllegalCharacter,
}

impl fmt::Display for DirectiveNameErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "name must not be empty",
            Self::TooLong => "name is too long",
            Self::IllegalStart => "name must start with a letter or '_'",
            Self::IllegalCharacter => "name may only contain letters, digits, '.', '_' and '-'",
        };
        f.write_str(msg)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn valid_names_pass() {
        for name in [
            "xdebug.mode",
            "opcache.enable",
            "opcache.jit_buffer_size",
            "zend.assertions",
            "_private",
            "short_open_tag",
            "a",
        ] {
            assert!(validate_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn invalid_names_are_rejected() {
        let cases: &[(&str, DirectiveNameErrorReason)] = &[
            ("", DirectiveNameErrorReason::Empty),
            ("1st", DirectiveNameErrorReason::IllegalStart),
            (".dot", DirectiveNameErrorReason::IllegalStart),
            ("-dash", DirectiveNameErrorReason::IllegalStart),
            ("has space", DirectiveNameErrorReason::IllegalCharacter),
            ("semi;colon", DirectiveNameErrorReason::IllegalCharacter),
            ("brack[et", DirectiveNameErrorReason::IllegalCharacter),
            ("eq=uals", DirectiveNameErrorReason::IllegalCharacter),
            ("new\nline", DirectiveNameErrorReason::IllegalCharacter),
        ];
        for (name, want) in cases {
            assert!(
                matches!(validate_name(name), Err(DirectiveError::Name { reason }) if reason == *want),
                "{name:?}"
            );
        }
        assert!(matches!(
            validate_name(&"x".repeat(MAX_NAME_LEN + 1)),
            Err(DirectiveError::Name {
                reason: DirectiveNameErrorReason::TooLong
            })
        ));
    }

    #[test]
    fn valid_values_pass() {
        for value in ["debug", "1", "off", "develop,debug", "256M", "/a/b c.log"] {
            assert!(validate_value(value).is_ok(), "{value}");
        }
    }

    #[test]
    fn invalid_values_are_rejected() {
        use crate::domain::php_settings::ValueErrorReason;
        let cases: &[(&str, ValueErrorReason)] = &[
            ("", ValueErrorReason::Empty),
            ("   ", ValueErrorReason::Empty),
            ("a\nb", ValueErrorReason::IllegalCharacter),
            ("a;b", ValueErrorReason::IllegalCharacter),
            ("a#b", ValueErrorReason::IllegalCharacter),
            ("a=b", ValueErrorReason::IllegalCharacter),
            ("a[b", ValueErrorReason::IllegalCharacter),
            ("a]b", ValueErrorReason::IllegalCharacter),
        ];
        for (value, want) in cases {
            assert!(
                matches!(validate_value(value), Err(DirectiveError::Value { reason }) if reason == *want),
                "{value:?}"
            );
        }
        assert!(matches!(
            validate_value(&"9".repeat(MAX_VALUE_LEN + 1)),
            Err(DirectiveError::Value {
                reason: ValueErrorReason::TooLong
            })
        ));
    }

    #[test]
    fn every_reserved_name_has_a_hint() {
        for name in [
            "extension",
            "zend_extension",
            "openssl.cafile",
            "curl.cainfo",
            "memory_limit",
            "max_execution_time",
            "max_input_time",
            "max_file_uploads",
            "upload_max_filesize",
            "post_max_size",
            "display_errors",
            "error_reporting",
        ] {
            assert!(reserved(name).is_some(), "{name}");
        }
        assert!(reserved("xdebug.mode").is_none());
        assert!(reserved("opcache.enable").is_none());
    }

    #[test]
    fn pool_prefix_is_reserved_and_points_at_the_pool_command() {
        for name in [
            "pm.max_children",
            "pm.start_servers",
            "pm.max_requests",
            "pm.min_spare_servers",
            "pm.",
        ] {
            let hint = reserved(name).unwrap_or_default();
            assert!(hint.contains("kaarrot php pool"), "{name}: {hint:?}");
        }
    }

    #[test]
    fn pool_reservation_is_a_prefix_not_a_bare_name_or_substring() {
        for name in ["pm", "pmx", "pm_max_children", "opcache.pm.thing"] {
            assert!(reserved(name).is_none(), "{name}");
        }
    }

    #[test]
    fn render_skips_pool_settings() {
        let directives = BTreeMap::from([
            ("pm.max_children".to_owned(), "32".to_owned()),
            ("xdebug.mode".to_owned(), "debug".to_owned()),
        ]);
        assert_eq!(render_ini_lines(&directives), "xdebug.mode = debug\n");
    }

    #[test]
    fn render_skips_invalid_and_reserved_entries() {
        let directives = BTreeMap::from([
            ("xdebug.mode".to_owned(), "debug".to_owned()),
            ("opcache.enable".to_owned(), " 1 ".to_owned()),
            ("bad name".to_owned(), "x".to_owned()),
            ("bad.value".to_owned(), "a;b".to_owned()),
            ("extension".to_owned(), "/evil.so".to_owned()),
            ("memory_limit".to_owned(), "1G".to_owned()),
        ]);
        assert_eq!(
            render_ini_lines(&directives),
            "opcache.enable = 1\nxdebug.mode = debug\n"
        );
        assert_eq!(render_ini_lines(&BTreeMap::new()), "");
    }

    #[test]
    fn error_display_non_empty() {
        for r in [
            DirectiveNameErrorReason::Empty,
            DirectiveNameErrorReason::TooLong,
            DirectiveNameErrorReason::IllegalStart,
            DirectiveNameErrorReason::IllegalCharacter,
        ] {
            assert!(!r.to_string().is_empty());
        }
    }
}
