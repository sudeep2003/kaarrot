use std::collections::BTreeMap;
use std::fmt;

use thiserror::Error;

const MAX_NAME_LEN: usize = 128;

const MAX_VALUE_LEN: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverrideDialect {
    MyCnf,
    PostgresConf,
    RedisConf,
}

#[must_use]
pub fn dialect_for(type_id: &str) -> Option<OverrideDialect> {
    match type_id {
        "mysql" | "mariadb" => Some(OverrideDialect::MyCnf),
        "postgres" => Some(OverrideDialect::PostgresConf),
        "redis" => Some(OverrideDialect::RedisConf),
        _ => None,
    }
}

#[must_use]
pub const fn file_ext(dialect: OverrideDialect) -> &'static str {
    match dialect {
        OverrideDialect::MyCnf => "cnf",
        OverrideDialect::PostgresConf | OverrideDialect::RedisConf => "conf",
    }
}

const RESERVED_MY_CNF: &[(&str, &str)] = &[
    (
        "port",
        "the port is managed with `kaarrot service set-port <service>`",
    ),
    ("datadir", "Kaarrot owns this service's data directory"),
    ("socket", "Kaarrot owns this service's socket path"),
    ("pid-file", "Kaarrot owns this service's pid file"),
    (
        "log-error",
        "Kaarrot owns the log path: read it with `kaarrot service logs <service>`",
    ),
    (
        "init-file",
        "Kaarrot runs its own bootstrap SQL from this file (passwordless root over loopback)",
    ),
    ("bind-address", "Kaarrot pins this service to loopback"),
    ("skip-name-resolve", "Kaarrot pins this service to loopback"),
];

const RESERVED_POSTGRES_CONF: &[(&str, &str)] = &[
    (
        "port",
        "the port is managed with `kaarrot service set-port <service>`",
    ),
    ("listen_addresses", "Kaarrot pins this service to loopback"),
    (
        "unix_socket_directories",
        "Kaarrot owns this service's socket configuration",
    ),
    (
        "logging_collector",
        "Kaarrot owns the log path: read it with `kaarrot service logs <service>`",
    ),
    (
        "hba_file",
        "Kaarrot pins authentication to the data directory it initialised",
    ),
    (
        "ident_file",
        "Kaarrot pins authentication to the data directory it initialised",
    ),
    (
        "shared_preload_libraries",
        "Kaarrot resolves preloaded libraries from the install tree",
    ),
    ("data_directory", "Kaarrot owns this service's data directory"),
    ("config_file", "Kaarrot owns this service's config file"),
    ("include", INCLUDE_HINT),
    ("include_dir", INCLUDE_HINT),
    ("include_if_exists", INCLUDE_HINT),
];

const RESERVED_REDIS_CONF: &[(&str, &str)] = &[
    (
        "port",
        "the port is managed with `kaarrot service set-port <service>`",
    ),
    ("bind", "Kaarrot pins this service to loopback"),
    ("protected-mode", "Kaarrot pins this service to loopback"),
    ("dir", "Kaarrot owns this service's data directory"),
    (
        "logfile",
        "Kaarrot owns the log path: read it with `kaarrot service logs <service>`",
    ),
    (
        "daemonize",
        "Kaarrot supervises this service in the foreground",
    ),
    ("include", INCLUDE_HINT),
    ("unixsocket", "Kaarrot owns this service's socket path"),
];

const INCLUDE_HINT: &str =
    "overrides may not load other config files; put hand edits in the 50-local file instead";

#[must_use]
pub fn reserved(dialect: OverrideDialect, name: &str) -> Option<&'static str> {
    let table = match dialect {
        OverrideDialect::MyCnf => RESERVED_MY_CNF,
        OverrideDialect::PostgresConf => RESERVED_POSTGRES_CONF,
        OverrideDialect::RedisConf => RESERVED_REDIS_CONF,
    };
    let needle = match dialect {
        OverrideDialect::MyCnf => name.replace('-', "_"),
        OverrideDialect::PostgresConf | OverrideDialect::RedisConf => name.to_owned(),
    };
    table
        .iter()
        .find(|(n, _)| match dialect {
            OverrideDialect::MyCnf => n.replace('-', "_").eq_ignore_ascii_case(&needle),
            OverrideDialect::PostgresConf | OverrideDialect::RedisConf => {
                n.eq_ignore_ascii_case(&needle)
            }
        })
        .map(|(_, hint)| *hint)
}

pub fn validate_name(name: &str) -> Result<(), OverrideError> {
    let err = |reason| Err(OverrideError::Name { reason });
    let Some(first) = name.chars().next() else {
        return err(OverrideNameErrorReason::Empty);
    };
    if name.len() > MAX_NAME_LEN {
        return err(OverrideNameErrorReason::TooLong);
    }
    if !(first.is_ascii_alphabetic() || first == '_') {
        return err(OverrideNameErrorReason::IllegalStart);
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return err(OverrideNameErrorReason::IllegalCharacter);
    }
    Ok(())
}

pub fn validate_value(dialect: OverrideDialect, value: &str) -> Result<(), OverrideError> {
    let err = |reason| Err(OverrideError::Value { reason });
    if value.is_empty() || value.chars().all(char::is_whitespace) {
        return err(OverrideValueErrorReason::Empty);
    }
    if value.len() > MAX_VALUE_LEN {
        return err(OverrideValueErrorReason::TooLong);
    }
    if value
        .chars()
        .any(|c| c.is_control() || matches!(c, ';' | '#'))
    {
        return err(OverrideValueErrorReason::IllegalCharacter);
    }
    let quoted = match dialect {
        OverrideDialect::MyCnf | OverrideDialect::RedisConf => {
            value.chars().any(|c| matches!(c, '\'' | '"'))
        }
        OverrideDialect::PostgresConf => false,
    };
    if quoted {
        return err(OverrideValueErrorReason::Quote);
    }
    Ok(())
}

#[must_use]
pub fn render_managed(dialect: OverrideDialect, overrides: &BTreeMap<String, String>) -> String {
    let ext = file_ext(dialect);
    let mut out = format!(
        "# Managed by Kaarrot — regenerated on every start; do not edit by hand.\n\
         # Set these with `kaarrot service set <service> <key> <value>`.\n\
         # Your own edits belong in 50-local.{ext} beside this file.\n"
    );
    if dialect == OverrideDialect::MyCnf {
        out.push_str("[mysqld]\n");
    }
    for (name, value) in overrides {
        if validate_name(name).is_err()
            || validate_value(dialect, value).is_err()
            || reserved(dialect, name).is_some()
        {
            continue;
        }
        let value = value.trim();
        out.push_str(name);
        match dialect {
            OverrideDialect::MyCnf => {
                out.push_str(" = ");
                out.push_str(value);
            }
            OverrideDialect::PostgresConf => {
                out.push_str(" = '");
                out.push_str(&value.replace('\'', "''"));
                out.push('\'');
            }
            OverrideDialect::RedisConf => {
                out.push(' ');
                out.push_str(value);
            }
        }
        out.push('\n');
    }
    out
}

#[must_use]
pub fn render_local_stub(dialect: OverrideDialect) -> String {
    let ext = file_ext(dialect);
    let (syntax, notes) = match dialect {
        OverrideDialect::MyCnf => (
            "name = value",
            "# Accumulating directives (plugin-load-add) append rather than replace,\n\
             # so setting one here adds to Kaarrot's value.\n\
             \n\
             [mysqld]\n",
        ),
        OverrideDialect::PostgresConf => (
            "name = value",
            "# postgresql.auto.conf (written by ALTER SYSTEM) is read after every\n\
             # include, so a directive set there outranks this file.\n",
        ),
        OverrideDialect::RedisConf => (
            "name value",
            "# Accumulating directives (save, client-output-buffer-limit) append\n\
             # rather than replace, so setting one here adds to Kaarrot's value.\n",
        ),
    };
    format!(
        "# Your own overrides. This file belongs to you: Kaarrot created it once and\n\
         # never rewrites it, so hand edits survive restarts.\n\
         #\n\
         # It is read after Kaarrot's own settings and after 10-kaarrot.{ext}, so a\n\
         # directive here wins. One directive per line, `{syntax}`.\n\
         #\n\
         # Restart the service to apply: `kaarrot service restart <service>`\n\
         #\n\
         # Directives Kaarrot manages itself (the port, data directory, socket,\n\
         # logging, loopback binding) are still refused here: `kaarrot doctor`\n\
         # flags them.\n\
         {notes}"
    )
}

#[must_use]
pub fn scan_local(dialect: OverrideDialect, content: &str) -> Vec<LocalOverrideIssue> {
    let mut issues = Vec::new();
    for (index, raw) in content.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if dialect == OverrideDialect::MyCnf
            && (line.starts_with(';') || line.starts_with('[') || line.starts_with('!'))
        {
            continue;
        }
        let line_number = index + 1;
        let Some(key) = local_line_key(dialect, line) else {
            issues.push(LocalOverrideIssue {
                line: line_number,
                key: None,
                problem: LocalOverrideProblem::Malformed,
            });
            continue;
        };
        if let Some(hint) = reserved(dialect, key) {
            issues.push(LocalOverrideIssue {
                line: line_number,
                key: Some(key.to_owned()),
                problem: LocalOverrideProblem::Reserved { hint },
            });
        }
    }
    issues
}

fn local_line_key(dialect: OverrideDialect, line: &str) -> Option<&str> {
    let (key, value) = match dialect {
        OverrideDialect::MyCnf => line
            .split_once('=')
            .map_or((line, ""), |(key, value)| (key.trim(), value.trim())),
        OverrideDialect::PostgresConf => {
            let (key, value) = line
                .split_once('=')
                .or_else(|| line.split_once(char::is_whitespace))?;
            (key.trim(), value.trim())
        }
        OverrideDialect::RedisConf => {
            let (key, value) = line.split_once(char::is_whitespace)?;
            (key.trim(), value.trim())
        }
    };
    if validate_name(key).is_err() {
        return None;
    }
    if value.is_empty() && dialect != OverrideDialect::MyCnf {
        return None;
    }
    Some(key)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalOverrideIssue {
    pub line: usize,
    pub key: Option<String>,
    pub problem: LocalOverrideProblem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LocalOverrideProblem {
    Reserved {
        hint: &'static str,
    },
    Malformed,
}

impl fmt::Display for LocalOverrideProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reserved { hint } => write!(f, "this directive is managed by Kaarrot: {hint}"),
            Self::Malformed => f.write_str("this line is not a directive"),
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OverrideError {
    #[error("invalid config override name: {reason}")]
    Name {
        reason: OverrideNameErrorReason,
    },
    #[error("invalid config override value: {reason}")]
    Value {
        reason: OverrideValueErrorReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OverrideNameErrorReason {
    Empty,
    TooLong,
    IllegalStart,
    IllegalCharacter,
}

impl fmt::Display for OverrideNameErrorReason {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OverrideValueErrorReason {
    Empty,
    TooLong,
    IllegalCharacter,
    Quote,
}

impl fmt::Display for OverrideValueErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "value must not be empty",
            Self::TooLong => "value is too long",
            Self::IllegalCharacter => "value may not contain control characters, ';' or '#'",
            Self::Quote => "value may not contain quote characters",
        };
        f.write_str(msg)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const DIALECTS: [OverrideDialect; 3] = [
        OverrideDialect::MyCnf,
        OverrideDialect::PostgresConf,
        OverrideDialect::RedisConf,
    ];

    #[test]
    fn dialect_is_known_for_config_backed_services_only() {
        let cases: &[(&str, Option<OverrideDialect>)] = &[
            ("mysql", Some(OverrideDialect::MyCnf)),
            ("mariadb", Some(OverrideDialect::MyCnf)),
            ("postgres", Some(OverrideDialect::PostgresConf)),
            ("redis", Some(OverrideDialect::RedisConf)),
            ("meilisearch", None),
            ("reverb", None),
            ("", None),
            ("MySQL", None),
            ("postgresql", None),
        ];
        for (type_id, want) in cases {
            assert_eq!(dialect_for(type_id), *want, "{type_id:?}");
        }
    }

    #[test]
    fn file_ext_is_cnf_only_for_the_mysql_family() {
        assert_eq!(file_ext(OverrideDialect::MyCnf), "cnf");
        assert_eq!(file_ext(OverrideDialect::PostgresConf), "conf");
        assert_eq!(file_ext(OverrideDialect::RedisConf), "conf");
    }

    #[test]
    fn valid_names_pass() {
        for name in [
            "max_connections",
            "innodb_buffer_pool_size",
            "protected-mode",
            "maxmemory",
            "work_mem",
            "_private",
            "a",
        ] {
            assert!(validate_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn invalid_names_are_rejected() {
        let cases: &[(&str, OverrideNameErrorReason)] = &[
            ("", OverrideNameErrorReason::Empty),
            ("1st", OverrideNameErrorReason::IllegalStart),
            ("-dash", OverrideNameErrorReason::IllegalStart),
            ("!includedir", OverrideNameErrorReason::IllegalStart),
            ("[mysqld]", OverrideNameErrorReason::IllegalStart),
            ("has space", OverrideNameErrorReason::IllegalCharacter),
            ("semi;colon", OverrideNameErrorReason::IllegalCharacter),
            ("brack[et", OverrideNameErrorReason::IllegalCharacter),
            ("eq=uals", OverrideNameErrorReason::IllegalCharacter),
            ("new\nline", OverrideNameErrorReason::IllegalCharacter),
        ];
        for (name, want) in cases {
            assert!(
                matches!(validate_name(name), Err(OverrideError::Name { reason }) if reason == *want),
                "{name:?}"
            );
        }
        assert!(matches!(
            validate_name(&"x".repeat(MAX_NAME_LEN + 1)),
            Err(OverrideError::Name {
                reason: OverrideNameErrorReason::TooLong
            })
        ));
    }

    #[test]
    fn valid_values_pass_in_every_dialect() {
        for dialect in DIALECTS {
            for value in [
                "500",
                "256M",
                "index_merge=on,index_merge_union=off",
                "900 1",
                "/var/lib/data",
                "ON",
            ] {
                assert!(
                    validate_value(dialect, value).is_ok(),
                    "{dialect:?} {value}"
                );
            }
        }
        assert!(validate_value(OverrideDialect::MyCnf, &"9".repeat(MAX_VALUE_LEN)).is_ok());
    }

    #[test]
    fn invalid_values_are_rejected_in_every_dialect() {
        let cases: &[(&str, OverrideValueErrorReason)] = &[
            ("", OverrideValueErrorReason::Empty),
            ("   ", OverrideValueErrorReason::Empty),
            ("a\nb", OverrideValueErrorReason::IllegalCharacter),
            ("a\rb", OverrideValueErrorReason::IllegalCharacter),
            ("a;b", OverrideValueErrorReason::IllegalCharacter),
            ("a#b", OverrideValueErrorReason::IllegalCharacter),
        ];
        for dialect in DIALECTS {
            for (value, want) in cases {
                assert!(
                    matches!(validate_value(dialect, value), Err(OverrideError::Value { reason }) if reason == *want),
                    "{dialect:?} {value:?}"
                );
            }
            assert!(matches!(
                validate_value(dialect, &"9".repeat(MAX_VALUE_LEN + 1)),
                Err(OverrideError::Value {
                    reason: OverrideValueErrorReason::TooLong
                })
            ));
        }
    }

    #[test]
    fn quotes_are_rejected_except_in_postgres_values() {
        for value in ["it's", "\"quoted\"", "a'b\"c"] {
            for dialect in [OverrideDialect::MyCnf, OverrideDialect::RedisConf] {
                assert!(
                    matches!(
                        validate_value(dialect, value),
                        Err(OverrideError::Value {
                            reason: OverrideValueErrorReason::Quote
                        })
                    ),
                    "{dialect:?} {value:?}"
                );
            }
            assert!(
                validate_value(OverrideDialect::PostgresConf, value).is_ok(),
                "{value:?}"
            );
        }
    }

    #[test]
    fn every_reserved_name_has_a_hint() {
        let cases: &[(OverrideDialect, &[&str])] = &[
            (
                OverrideDialect::MyCnf,
                &[
                    "port",
                    "datadir",
                    "socket",
                    "pid-file",
                    "log-error",
                    "init-file",
                    "bind-address",
                    "skip-name-resolve",
                ],
            ),
            (
                OverrideDialect::PostgresConf,
                &[
                    "port",
                    "listen_addresses",
                    "unix_socket_directories",
                    "logging_collector",
                    "hba_file",
                    "ident_file",
                    "shared_preload_libraries",
                    "data_directory",
                    "config_file",
                    "include",
                    "include_dir",
                    "include_if_exists",
                ],
            ),
            (
                OverrideDialect::RedisConf,
                &[
                    "port",
                    "bind",
                    "protected-mode",
                    "dir",
                    "logfile",
                    "daemonize",
                    "include",
                    "unixsocket",
                ],
            ),
        ];
        for (dialect, names) in cases {
            for name in *names {
                let hint = reserved(*dialect, name).unwrap_or_default();
                assert!(!hint.is_empty(), "{dialect:?} {name}");
            }
        }
    }

    #[test]
    fn settable_names_are_not_reserved() {
        let cases: &[(OverrideDialect, &[&str])] = &[
            (
                OverrideDialect::MyCnf,
                &[
                    "max_connections",
                    "innodb_buffer_pool_size",
                    "sql_mode",
                    "bind",
                    "logfile",
                ],
            ),
            (
                OverrideDialect::PostgresConf,
                &["work_mem", "max_connections", "datadir", "bind-address"],
            ),
            (
                OverrideDialect::RedisConf,
                &[
                    "save",
                    "appendonly",
                    "maxmemory",
                    "maxmemory-policy",
                    "datadir",
                    "listen_addresses",
                ],
            ),
        ];
        for (dialect, names) in cases {
            for name in *names {
                assert!(reserved(*dialect, name).is_none(), "{dialect:?} {name}");
            }
        }
    }

    #[test]
    fn mycnf_reservations_ignore_dash_underscore_spelling() {
        for name in [
            "bind-address",
            "bind_address",
            "pid_file",
            "pid-file",
            "log_error",
            "init_file",
            "skip_name_resolve",
        ] {
            assert!(reserved(OverrideDialect::MyCnf, name).is_some(), "{name}");
        }
        assert!(reserved(OverrideDialect::PostgresConf, "listen-addresses").is_none());
        assert!(reserved(OverrideDialect::RedisConf, "protected_mode").is_none());
    }

    #[test]
    fn reservations_ignore_letter_case_in_every_dialect() {
        for name in ["BIND-ADDRESS", "Bind_Address", "PORT", "Init-File"] {
            assert!(reserved(OverrideDialect::MyCnf, name).is_some(), "{name}");
        }
        for name in [
            "LISTEN_ADDRESSES",
            "Listen_Addresses",
            "Port",
            "Data_Directory",
        ] {
            assert!(
                reserved(OverrideDialect::PostgresConf, name).is_some(),
                "{name}"
            );
        }
        for name in ["BIND", "Protected-Mode", "PORT", "Logfile"] {
            assert!(
                reserved(OverrideDialect::RedisConf, name).is_some(),
                "{name}"
            );
        }
        assert!(reserved(OverrideDialect::RedisConf, "SAVE").is_none());
        assert!(reserved(OverrideDialect::MyCnf, "MAX_CONNECTIONS").is_none());
    }

    #[test]
    fn render_managed_uses_the_dialect_line_form() {
        let overrides = BTreeMap::from([
            ("max_connections".to_owned(), "500".to_owned()),
            ("maxmemory".to_owned(), " 256mb ".to_owned()),
        ]);
        let my = render_managed(OverrideDialect::MyCnf, &overrides);
        assert!(my.contains("[mysqld]\n"), "{my}");
        assert!(my.contains("max_connections = 500\n"), "{my}");
        assert!(my.contains("maxmemory = 256mb\n"), "{my}");

        let redis = render_managed(OverrideDialect::RedisConf, &overrides);
        assert!(!redis.contains("[mysqld]"), "{redis}");
        assert!(redis.contains("maxmemory 256mb\n"), "{redis}");

        let pg = render_managed(OverrideDialect::PostgresConf, &overrides);
        assert!(pg.contains("max_connections = '500'\n"), "{pg}");
    }

    #[test]
    fn render_managed_single_quotes_are_doubled_for_postgres() {
        let overrides = BTreeMap::from([("search_path".to_owned(), "it's mine".to_owned())]);
        let pg = render_managed(OverrideDialect::PostgresConf, &overrides);
        assert!(pg.contains("search_path = 'it''s mine'\n"), "{pg}");
    }

    #[test]
    fn render_managed_skips_invalid_and_reserved_entries() {
        let overrides = BTreeMap::from([
            ("max_connections".to_owned(), "500".to_owned()),
            ("bind_address".to_owned(), "0.0.0.0".to_owned()),
            ("datadir".to_owned(), "/tmp/x".to_owned()),
            ("bad name".to_owned(), "1".to_owned()),
            ("bad_value".to_owned(), "a\nb".to_owned()),
            ("quoted".to_owned(), "\"x".to_owned()),
        ]);
        let rendered = render_managed(OverrideDialect::MyCnf, &overrides);
        let directives: Vec<&str> = rendered
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with('['))
            .collect();
        assert_eq!(directives, vec!["max_connections = 500"]);
    }

    #[test]
    fn render_managed_of_an_empty_map_is_header_only() {
        for dialect in DIALECTS {
            let rendered = render_managed(dialect, &BTreeMap::new());
            assert!(
                rendered
                    .lines()
                    .all(|l| l.starts_with('#') || l == "[mysqld]"),
                "{dialect:?} {rendered}"
            );
            assert!(rendered.starts_with("# Managed by Kaarrot"), "{dialect:?}");
        }
    }

    #[test]
    fn local_stub_is_all_comments_apart_from_the_mysql_group() {
        for dialect in DIALECTS {
            let stub = render_local_stub(dialect);
            for line in stub.lines().filter(|l| !l.trim().is_empty()) {
                let allowed = line.starts_with('#')
                    || (dialect == OverrideDialect::MyCnf && line == "[mysqld]");
                assert!(allowed, "{dialect:?}: {line}");
            }
            assert!(stub.contains("kaarrot service restart"), "{dialect:?}");
            assert!(stub.contains("never rewrites it"), "{dialect:?}");
        }
        assert!(render_local_stub(OverrideDialect::MyCnf).contains("\n[mysqld]\n"));
        assert!(render_local_stub(OverrideDialect::PostgresConf).contains("postgresql.auto.conf"));
        assert!(render_local_stub(OverrideDialect::RedisConf).contains("save"));
    }

    #[test]
    fn scan_local_accepts_a_clean_file() {
        let cases: &[(OverrideDialect, &str)] = &[
            (
                OverrideDialect::MyCnf,
                "# a comment\n; another\n[mysqld]\n!includedir /x\n\nmax_connections = 500\nskip-external-locking\n",
            ),
            (
                OverrideDialect::PostgresConf,
                "# a comment\n\nwork_mem = 8MB\nmax_connections 200\n",
            ),
            (
                OverrideDialect::RedisConf,
                "# a comment\n\nmaxmemory 256mb\nsave 900 1\n",
            ),
        ];
        for (dialect, content) in cases {
            assert!(scan_local(*dialect, content).is_empty(), "{dialect:?}");
        }
        for dialect in DIALECTS {
            assert!(scan_local(dialect, "").is_empty(), "{dialect:?}");
            assert!(
                scan_local(dialect, &render_local_stub(dialect)).is_empty(),
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn scan_local_flags_reserved_directives_with_their_hint() {
        let cases: &[(OverrideDialect, &str, usize, &str)] = &[
            (
                OverrideDialect::MyCnf,
                "bind_address = 0.0.0.0\n",
                1,
                "bind_address",
            ),
            (
                OverrideDialect::MyCnf,
                "# note\nskip-name-resolve\n",
                2,
                "skip-name-resolve",
            ),
            (OverrideDialect::PostgresConf, "\nport = 6000\n", 2, "port"),
            (
                OverrideDialect::RedisConf,
                "maxmemory 1gb\ndaemonize yes\n",
                2,
                "daemonize",
            ),
        ];
        for (dialect, content, line, key) in cases {
            let issues = scan_local(*dialect, content);
            assert_eq!(issues.len(), 1, "{dialect:?} {content:?}");
            let issue = issues.first().unwrap();
            assert_eq!(issue.line, *line);
            assert_eq!(issue.key.as_deref(), Some(*key));
            assert!(
                matches!(issue.problem, LocalOverrideProblem::Reserved { hint } if !hint.is_empty()),
                "{dialect:?} {content:?}"
            );
        }
    }

    #[test]
    fn scan_local_flags_lines_that_are_not_directives() {
        let cases: &[(OverrideDialect, &str, usize)] = &[
            (OverrideDialect::MyCnf, "this is not valid\n", 1),
            (OverrideDialect::MyCnf, "1bad = 2\n", 1),
            (OverrideDialect::PostgresConf, "just_a_key\n", 1),
            (OverrideDialect::PostgresConf, "[mysqld]\n", 1),
            (OverrideDialect::RedisConf, "maxmemory\n", 1),
            (OverrideDialect::RedisConf, "= 5\n", 1),
        ];
        for (dialect, content, line) in cases {
            let issues = scan_local(*dialect, content);
            assert_eq!(issues.len(), 1, "{dialect:?} {content:?}");
            let issue = issues.first().unwrap();
            assert_eq!(issue.line, *line, "{content:?}");
            assert_eq!(issue.key, None, "{content:?}");
            assert_eq!(
                issue.problem,
                LocalOverrideProblem::Malformed,
                "{content:?}"
            );
        }
    }

    #[test]
    fn error_display_non_empty() {
        for r in [
            OverrideNameErrorReason::Empty,
            OverrideNameErrorReason::TooLong,
            OverrideNameErrorReason::IllegalStart,
            OverrideNameErrorReason::IllegalCharacter,
        ] {
            assert!(!r.to_string().is_empty());
        }
        for r in [
            OverrideValueErrorReason::Empty,
            OverrideValueErrorReason::TooLong,
            OverrideValueErrorReason::IllegalCharacter,
            OverrideValueErrorReason::Quote,
        ] {
            assert!(!r.to_string().is_empty());
        }
        for p in [
            LocalOverrideProblem::Reserved { hint: "hint" },
            LocalOverrideProblem::Malformed,
        ] {
            assert!(!p.to_string().is_empty());
        }
        assert!(!OverrideError::Name {
            reason: OverrideNameErrorReason::Empty
        }
        .to_string()
        .is_empty());
        assert!(!OverrideError::Value {
            reason: OverrideValueErrorReason::Quote
        }
        .to_string()
        .is_empty());
    }
}
