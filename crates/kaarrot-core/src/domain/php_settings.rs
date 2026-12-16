use std::fmt;

use thiserror::Error;

const MAX_VALUE_LEN: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bytes { allow_unlimited: bool },
    Int,
    Flag,
    ErrorReporting,
}

struct Spec {
    name: &'static str,
    kind: Kind,
    default: &'static str,
    cli: bool,
}

const SETTINGS: &[Spec] = &[
    Spec {
        name: "memory_limit",
        kind: Kind::Bytes {
            allow_unlimited: true,
        },
        default: "512M",
        cli: true,
    },
    Spec {
        name: "max_execution_time",
        kind: Kind::Int,
        default: "60",
        cli: true,
    },
    Spec {
        name: "max_input_time",
        kind: Kind::Int,
        default: "60",
        cli: false,
    },
    Spec {
        name: "max_file_uploads",
        kind: Kind::Int,
        default: "20",
        cli: false,
    },
    Spec {
        name: "upload_max_filesize",
        kind: Kind::Bytes {
            allow_unlimited: false,
        },
        default: "100M",
        cli: false,
    },
    Spec {
        name: "post_max_size",
        kind: Kind::Bytes {
            allow_unlimited: false,
        },
        default: "100M",
        cli: false,
    },
    Spec {
        name: "display_errors",
        kind: Kind::Flag,
        default: "On",
        cli: true,
    },
    Spec {
        name: "error_reporting",
        kind: Kind::ErrorReporting,
        default: "E_ALL",
        cli: true,
    },
];

fn spec(name: &str) -> Option<&'static Spec> {
    SETTINGS.iter().find(|s| s.name == name)
}

#[must_use]
pub fn is_supported(name: &str) -> bool {
    spec(name).is_some()
}

#[must_use]
pub fn supported_names() -> Vec<&'static str> {
    SETTINGS.iter().map(|s| s.name).collect()
}

#[must_use]
pub fn default_settings() -> Vec<(&'static str, &'static str)> {
    SETTINGS.iter().map(|s| (s.name, s.default)).collect()
}

#[must_use]
pub fn applies_to_cli(name: &str) -> bool {
    spec(name).is_some_and(|s| s.cli)
}

#[must_use]
pub fn render_cli_ini(settings: &std::collections::BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for s in SETTINGS.iter().filter(|s| s.cli) {
        if let Some(raw) = settings.get(s.name) {
            if validate_value(s.name, raw).is_ok() {
                out.push_str(s.name);
                out.push_str(" = ");
                out.push_str(&canonical_value(s.name, raw));
                out.push('\n');
            }
        }
    }
    out
}

#[must_use]
pub fn render_cli_ini_with_ext(
    settings: &std::collections::BTreeMap<String, String>,
    extensions: &[(&str, bool)],
) -> String {
    let mut out = render_cli_ini(settings);
    for (path, zend) in extensions {
        if path
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\0'))
        {
            continue;
        }
        let directive = if *zend { "zend_extension" } else { "extension" };
        out.push_str(directive);
        out.push_str(" = \"");
        out.push_str(path);
        out.push_str("\"\n");
    }
    out
}

#[must_use]
pub fn sanitize_ca_bundle_path(path: &std::path::Path) -> Option<String> {
    let s = path.to_str()?;
    if s.chars().any(|c| c.is_control() || matches!(c, ';' | '#')) {
        return None;
    }
    Some(s.to_owned())
}

#[must_use]
pub fn render_cover_ini(base: &str, pcov_so: &std::path::Path) -> Option<String> {
    let path = sanitize_ca_bundle_path(pcov_so)?;
    let mut out = base.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("extension = ");
    out.push_str(&path);
    out.push_str("\npcov.enabled = 1\n");
    Some(out)
}

#[must_use]
pub fn merge_effective(
    global: &std::collections::BTreeMap<String, String>,
    overrides: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    global
        .iter()
        .chain(overrides.iter())
        .filter(|(k, _)| is_supported(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

#[must_use]
pub fn directive(name: &str) -> Option<&'static str> {
    spec(name).map(|s| match s.kind {
        Kind::Flag => "php_flag",
        _ => "php_value",
    })
}

pub fn validate_value(name: &str, value: &str) -> Result<(), PhpSettingError> {
    let spec = spec(name).ok_or_else(|| PhpSettingError::Unsupported {
        name: name.to_owned(),
    })?;
    let err = |reason| PhpSettingError::InvalidValue {
        name: name.to_owned(),
        reason,
    };

    if value.is_empty() || value.chars().all(char::is_whitespace) {
        return Err(err(ValueErrorReason::Empty));
    }
    if value.len() > MAX_VALUE_LEN {
        return Err(err(ValueErrorReason::TooLong));
    }
    for c in value.chars() {
        if c.is_control() || matches!(c, '[' | ']' | '=' | ';' | '#') {
            return Err(err(ValueErrorReason::IllegalCharacter));
        }
    }

    let t = value.trim();
    let ok = match spec.kind {
        Kind::Bytes { allow_unlimited } => is_byte_size(t, allow_unlimited),
        Kind::Int => is_uint(t),
        Kind::Flag => parse_flag(t).is_some(),
        Kind::ErrorReporting => is_error_reporting(t),
    };
    if ok {
        Ok(())
    } else {
        Err(err(match spec.kind {
            Kind::Bytes { .. } => ValueErrorReason::NotAByteSize,
            Kind::Int => ValueErrorReason::NotAnInteger,
            Kind::Flag => ValueErrorReason::NotABoolean,
            Kind::ErrorReporting => ValueErrorReason::NotErrorReporting,
        }))
    }
}

#[must_use]
pub fn canonical_value(name: &str, value: &str) -> String {
    match spec(name).map(|s| s.kind) {
        Some(Kind::Flag) => match parse_flag(value.trim()) {
            Some(true) => "On".to_owned(),
            Some(false) => "Off".to_owned(),
            None => value.trim().to_owned(),
        },
        _ => value.trim().to_owned(),
    }
}

fn is_byte_size(s: &str, allow_unlimited: bool) -> bool {
    if allow_unlimited && s == "-1" {
        return true;
    }
    let digits = match s.strip_suffix(['K', 'M', 'G', 'k', 'm', 'g']) {
        Some(rest) => rest,
        None => s,
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn is_uint(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_flag(s: &str) -> Option<bool> {
    match s.to_ascii_lowercase().as_str() {
        "on" | "1" | "true" => Some(true),
        "off" | "0" | "false" => Some(false),
        _ => None,
    }
}

fn is_error_reporting(s: &str) -> bool {
    s.chars().any(|c| !c.is_whitespace())
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '_' | ' ' | '&' | '|' | '~' | '^' | '(' | ')' | '-')
        })
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PhpSettingError {
    #[error("unknown PHP setting {name:?}")]
    Unsupported {
        name: String,
    },
    #[error("invalid value for PHP setting {name:?}: {reason}")]
    InvalidValue {
        name: String,
        reason: ValueErrorReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValueErrorReason {
    Empty,
    TooLong,
    IllegalCharacter,
    NotAByteSize,
    NotAnInteger,
    NotABoolean,
    NotErrorReporting,
}

impl fmt::Display for ValueErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "value must not be empty",
            Self::TooLong => "value is too long",
            Self::IllegalCharacter => "value contains a control or reserved character ([ ] = ; #)",
            Self::NotAByteSize => "expected a byte size like 256M, 1G, or -1",
            Self::NotAnInteger => "expected a non-negative integer",
            Self::NotABoolean => "expected On or Off",
            Self::NotErrorReporting => {
                "expected an integer or a constant like E_ALL & ~E_DEPRECATED"
            }
        };
        f.write_str(msg)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn supported_set_and_directives() {
        assert!(is_supported("memory_limit"));
        assert!(!is_supported("allow_url_fopen"));
        assert_eq!(directive("memory_limit"), Some("php_value"));
        assert_eq!(directive("display_errors"), Some("php_flag"));
        assert_eq!(directive("nope"), None);
        assert_eq!(supported_names().len(), 8);
    }

    #[test]
    fn default_settings_cover_all_and_are_valid() {
        let defaults = default_settings();
        assert_eq!(defaults.len(), 8);
        for (name, value) in &defaults {
            assert!(validate_value(name, value).is_ok(), "{name}={value}");
        }
        assert!(defaults.contains(&("memory_limit", "512M")));
        assert!(defaults.contains(&("error_reporting", "E_ALL")));
    }

    #[test]
    fn sanitize_ca_bundle_path_accepts_clean_paths_and_rejects_ini_metachars() {
        use std::path::Path;
        assert_eq!(
            sanitize_ca_bundle_path(Path::new(
                "/Users/x/Library/Application Support/io.kaarrot.Kaarrot/cacert.pem"
            ))
            .as_deref(),
            Some("/Users/x/Library/Application Support/io.kaarrot.Kaarrot/cacert.pem")
        );
        assert!(sanitize_ca_bundle_path(Path::new("/d/ca\ncert.pem")).is_none());
        assert!(sanitize_ca_bundle_path(Path::new("/d/ca;cert.pem")).is_none());
        assert!(sanitize_ca_bundle_path(Path::new("/d/ca#cert.pem")).is_none());
    }

    #[test]
    fn render_cover_ini_appends_pcov_directives() {
        use std::path::Path;
        let pcov = Path::new("/d/pcov.so");
        assert_eq!(
            render_cover_ini("", pcov).as_deref(),
            Some("extension = /d/pcov.so\npcov.enabled = 1\n")
        );
        assert_eq!(
            render_cover_ini("memory_limit = 512M\n", pcov).as_deref(),
            Some("memory_limit = 512M\nextension = /d/pcov.so\npcov.enabled = 1\n")
        );
    }

    #[test]
    fn render_cover_ini_inserts_separator_when_base_lacks_trailing_newline() {
        use std::path::Path;
        let pcov = Path::new("/d/pcov.so");
        assert_eq!(
            render_cover_ini("memory_limit = 512M", pcov).as_deref(),
            Some("memory_limit = 512M\nextension = /d/pcov.so\npcov.enabled = 1\n")
        );
    }

    #[test]
    fn render_cover_ini_appends_after_an_existing_pcov_directive() {
        use std::path::Path;
        let base = "pcov.enabled = 0\n";
        let got = render_cover_ini(base, Path::new("/d/pcov.so")).unwrap();
        assert!(got.starts_with(base));
        assert!(got.ends_with("extension = /d/pcov.so\npcov.enabled = 1\n"));
    }

    #[test]
    fn render_cover_ini_rejects_an_unsafe_pcov_path() {
        use std::path::Path;
        assert!(render_cover_ini("", Path::new("/d/pc;ov.so")).is_none());
        assert!(render_cover_ini("", Path::new("/d/pc\nov.so")).is_none());
    }

    #[test]
    fn render_cli_ini_with_ext_double_quotes_paths() {
        let settings = std::collections::BTreeMap::new();
        let exts = [
            ("/opt/php/pecl/scrypt.so", false),
            ("/space dir/xdebug.so", true),
        ];
        assert_eq!(
            render_cli_ini_with_ext(&settings, &exts),
            "extension = \"/opt/php/pecl/scrypt.so\"\n\
             zend_extension = \"/space dir/xdebug.so\"\n"
        );
    }

    #[test]
    fn render_cli_ini_with_ext_appends_after_settings_and_skips_unsafe() {
        let settings =
            std::collections::BTreeMap::from([("memory_limit".to_owned(), "512M".to_owned())]);
        let exts = [("/a/ok.so", false), ("/a/ev\"il.so", false)];
        let out = render_cli_ini_with_ext(&settings, &exts);
        assert!(out.starts_with("memory_limit = 512M\n"));
        assert!(out.contains("extension = \"/a/ok.so\"\n"));
        assert!(!out.contains("ev\"il"));
    }

    #[test]
    fn cli_subset_and_ini_render() {
        assert!(applies_to_cli("memory_limit"));
        assert!(applies_to_cli("display_errors"));
        assert!(!applies_to_cli("upload_max_filesize"));
        assert!(!applies_to_cli("nope"));

        let settings: std::collections::BTreeMap<String, String> = default_settings()
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let ini = render_cli_ini(&settings);
        assert!(ini.contains("memory_limit = 512M\n"));
        assert!(ini.contains("display_errors = On\n"));
        assert!(!ini.contains("upload_max_filesize"));
        assert!(!ini.contains("post_max_size"));
    }

    #[test]
    fn merge_effective_override_precedence_and_filtering() {
        use std::collections::BTreeMap;
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };

        let global = map(&[("memory_limit", "512M"), ("max_execution_time", "60")]);
        let overrides = map(&[("memory_limit", "1G")]);
        let merged = merge_effective(&global, &overrides);
        assert_eq!(merged.get("memory_limit").map(String::as_str), Some("1G"));
        assert_eq!(
            merged.get("max_execution_time").map(String::as_str),
            Some("60")
        );

        let override_only = merge_effective(&BTreeMap::new(), &map(&[("display_errors", "Off")]));
        assert_eq!(
            override_only.get("display_errors").map(String::as_str),
            Some("Off")
        );

        let dropped = merge_effective(
            &map(&[("allow_url_fopen", "1")]),
            &map(&[("not_a_setting", "x")]),
        );
        assert!(dropped.is_empty());

        assert!(merge_effective(&BTreeMap::new(), &BTreeMap::new()).is_empty());
    }

    #[test]
    fn unsupported_name_is_rejected() {
        assert!(matches!(
            validate_value("allow_url_fopen", "1"),
            Err(PhpSettingError::Unsupported { .. })
        ));
    }

    #[test]
    fn byte_sizes() {
        for v in ["256M", "1G", "512m", "1024", "100K", "-1"] {
            assert!(validate_value("memory_limit", v).is_ok(), "{v}");
        }
        for v in ["256MB", "1.5G", "M", "12X", "-5", "-1K"] {
            assert!(validate_value("memory_limit", v).is_err(), "{v}");
        }
        assert!(validate_value("upload_max_filesize", "-1").is_err());
        assert!(validate_value("upload_max_filesize", "100M").is_ok());
    }

    #[test]
    fn integers() {
        assert!(validate_value("max_execution_time", "0").is_ok());
        assert!(validate_value("max_execution_time", "300").is_ok());
        assert!(validate_value("max_file_uploads", "20").is_ok());
        assert!(validate_value("max_execution_time", "30s").is_err());
        assert!(validate_value("max_execution_time", "-1").is_err());
    }

    #[test]
    fn flags_validate_and_canonicalise() {
        for v in ["On", "off", "1", "0", "true", "FALSE"] {
            assert!(validate_value("display_errors", v).is_ok(), "{v}");
        }
        assert!(validate_value("display_errors", "yes").is_err());
        assert_eq!(canonical_value("display_errors", "on"), "On");
        assert_eq!(canonical_value("display_errors", "0"), "Off");
        assert_eq!(canonical_value("memory_limit", "  512M "), "512M");
    }

    #[test]
    fn error_reporting_accepts_constants_and_ints() {
        for v in [
            "E_ALL",
            "E_ALL & ~E_DEPRECATED & ~E_NOTICE",
            "22519",
            "E_ALL | E_STRICT",
        ] {
            assert!(validate_value("error_reporting", v).is_ok(), "{v}");
        }
        assert!(validate_value("error_reporting", "   ").is_err());
    }

    #[test]
    fn injection_attempts_are_rejected() {
        assert!(validate_value("memory_limit", "1\nuser = root").is_err());
        assert!(validate_value("memory_limit", "256M; evil").is_err());
        assert!(validate_value("error_reporting", "E_ALL # comment").is_err());
        assert!(validate_value("error_reporting", "E_ALL]").is_err());
        assert!(validate_value("memory_limit", "256M=x").is_err());
        assert!(validate_value("memory_limit", &"9".repeat(MAX_VALUE_LEN + 1)).is_err());
        assert!(validate_value("memory_limit", "   ").is_err());
        assert!(validate_value("memory_limit", "").is_err());
    }
}
