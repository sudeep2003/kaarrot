use kaarrot_core::LogLevel;

#[must_use]
pub fn classify(line: &str) -> LogLevel {
    tracing_fmt(line)
        .or_else(|| mysql(line))
        .or_else(|| laravel_console(line))
        .or_else(|| laravel_log(line))
        .or_else(|| laravel_job(line))
        .or_else(|| php_cli(line))
        .or_else(|| apache(line))
        .or_else(|| nginx(line))
        .or_else(|| redis(line))
        .or_else(|| generic(line))
        .unwrap_or(LogLevel::Info)
}

#[must_use]
pub fn tracing_fmt(line: &str) -> Option<LogLevel> {
    if !has_shape(line, "dddd-dd-ddTdd:dd:dd") {
        return None;
    }
    let mut tokens = line.split_ascii_whitespace();
    let _timestamp = tokens.next()?;
    level_word(tokens.next()?)
}

#[must_use]
pub fn mysql(line: &str) -> Option<LogLevel> {
    if !has_shape(line, "dddd-dd-ddTdd:dd:dd") {
        return None;
    }
    let (tag, _) = first_bracket(line)?;
    level_word(tag)
}

#[must_use]
pub fn apache(line: &str) -> Option<LogLevel> {
    if !line.starts_with('[') {
        return None;
    }
    let (_date, rest) = first_bracket(line)?;
    let (tag, _) = first_bracket(rest)?;
    let level = tag.rsplit_once(':').map_or(tag, |(_module, level)| level);
    level_word(level)
}

#[must_use]
pub fn nginx(line: &str) -> Option<LogLevel> {
    if !has_shape(line, "dddd/dd/dd dd:dd:dd") {
        return None;
    }
    let (tag, _) = first_bracket(line)?;
    level_word(tag)
}

#[must_use]
pub fn redis(line: &str) -> Option<LogLevel> {
    let mut tokens = line.split_ascii_whitespace();
    let (pid, role) = tokens.next()?.split_once(':')?;
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if role.len() != 1 || !role.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    match tokens.nth(4)? {
        "." => Some(LogLevel::Debug),
        "-" => Some(LogLevel::Info),
        "*" => Some(LogLevel::Notice),
        "#" => Some(LogLevel::Warn),
        _ => None,
    }
}

#[must_use]
pub fn generic(line: &str) -> Option<LogLevel> {
    if !line.starts_with('[') {
        return None;
    }
    let (first, rest) = first_bracket(line)?;
    if let Some(level) = level_word(first) {
        return Some(level);
    }
    let word = rest.trim_start().split_ascii_whitespace().next()?;
    level_word(word.strip_suffix(':')?)
}

#[must_use]
pub fn laravel_console(line: &str) -> Option<LogLevel> {
    let rest = line.trim_start();
    let word_len = rest.find(|c: char| !c.is_ascii_uppercase())?;
    let (word, tail) = (rest.get(..word_len)?, rest.get(word_len..)?);
    let message = tail.strip_prefix("  ")?;
    if message.trim().is_empty() {
        return None;
    }
    match word {
        "ERROR" | "FATAL" | "CRITICAL" => Some(LogLevel::Error),
        "WARN" | "WARNING" => Some(LogLevel::Warn),
        "NOTICE" => Some(LogLevel::Notice),
        "INFO" => Some(LogLevel::Info),
        "DEBUG" => Some(LogLevel::Debug),
        _ => None,
    }
}

#[must_use]
pub fn laravel_log(line: &str) -> Option<LogLevel> {
    if !has_shape(line, "[dddd-dd-dd dd:dd:dd]") {
        return None;
    }
    let mut rest = line.get(21..)?.trim_start();
    if rest.starts_with('[') {
        rest = first_bracket(rest)?.1.trim_start();
    }
    let token = rest.split_ascii_whitespace().next()?;
    if token == "Failed:" {
        return Some(LogLevel::Error);
    }
    let (channel, level) = token.strip_suffix(':')?.rsplit_once('.')?;
    if channel.is_empty()
        || !channel
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    level_word(level)
}

#[must_use]
pub fn laravel_job(line: &str) -> Option<LogLevel> {
    let trimmed = line.trim();
    if !has_shape(trimmed, "dddd-dd-dd dd:dd:dd") {
        return None;
    }
    (trimmed.split_ascii_whitespace().next_back()? == "FAIL").then_some(LogLevel::Error)
}

#[must_use]
pub fn php_cli(line: &str) -> Option<LogLevel> {
    let mut rest = line;
    if rest.starts_with('[') {
        rest = first_bracket(rest)?.1.trim_start().strip_prefix("PHP ")?;
    } else if let Some(after) = rest.strip_prefix("PHP ") {
        rest = after;
    }
    let (kind, message) = rest.split_once(':')?;
    if !message.starts_with(char::is_whitespace) {
        return None;
    }
    match kind.to_ascii_lowercase().as_str() {
        "fatal error"
        | "parse error"
        | "catchable fatal error"
        | "recoverable fatal error"
        | "core error"
        | "compile error"
        | "user error" => Some(LogLevel::Error),
        "warning" | "core warning" | "compile warning" | "user warning" => Some(LogLevel::Warn),
        "notice" | "user notice" | "deprecated" | "user deprecated" | "strict standards" => {
            Some(LogLevel::Notice)
        }
        _ => None,
    }
}

const LEVEL_WORDS: &[(&str, LogLevel)] = &[
    ("emerg", LogLevel::Error),
    ("emergency", LogLevel::Error),
    ("alert", LogLevel::Error),
    ("crit", LogLevel::Error),
    ("critical", LogLevel::Error),
    ("error", LogLevel::Error),
    ("err", LogLevel::Error),
    ("fatal", LogLevel::Error),
    ("warn", LogLevel::Warn),
    ("warning", LogLevel::Warn),
    ("notice", LogLevel::Notice),
    ("system", LogLevel::Notice),
    ("info", LogLevel::Info),
    ("information", LogLevel::Info),
    ("note", LogLevel::Info),
    ("verbose", LogLevel::Info),
    ("debug", LogLevel::Debug),
    ("trace", LogLevel::Debug),
    ("trace1", LogLevel::Debug),
    ("trace2", LogLevel::Debug),
    ("trace3", LogLevel::Debug),
    ("trace4", LogLevel::Debug),
    ("trace5", LogLevel::Debug),
    ("trace6", LogLevel::Debug),
    ("trace7", LogLevel::Debug),
    ("trace8", LogLevel::Debug),
];

#[must_use]
fn level_word(word: &str) -> Option<LogLevel> {
    let word = word.trim();
    if word.is_empty() {
        return None;
    }
    LEVEL_WORDS
        .iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(word))
        .map(|(_, level)| *level)
}

#[must_use]
fn first_bracket(s: &str) -> Option<(&str, &str)> {
    let open = s.find('[')?;
    let after_open = s.get(open + 1..)?;
    let close = after_open.find(']')?;
    Some((after_open.get(..close)?, after_open.get(close + 1..)?))
}

#[must_use]
fn has_shape(s: &str, shape: &str) -> bool {
    let mut actual = s.chars();
    shape.chars().all(|want| match (want, actual.next()) {
        ('d', Some(c)) => c.is_ascii_digit(),
        (_, Some(c)) => c == want,
        (_, None) => false,
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    const TABLE: &[(&str, LogLevel, &str)] = &[
        (
            "2026-09-05T20:22:06.438386Z 0 [System] [MY-010116] [Server] mysqld.exe (mysqld 8.0.39) starting as process 11620",
            LogLevel::Notice,
            "mysql: [System] lifecycle line — the wall-of-red case",
        ),
        (
            "2026-05-31T14:56:10.938849Z 1 [System] [MY-013576] [InnoDB] InnoDB initialization has started.",
            LogLevel::Notice,
            "mysql: [System] from a non-Server subsystem",
        ),
        (
            "2026-09-05T20:22:06.451914Z 0 [Warning] [MY-010075] [Server] No existing UUID has been found",
            LogLevel::Warn,
            "mysql: [Warning] is warn, not error",
        ),
        (
            "2026-09-05T20:22:06.456005Z 1 [ERROR] [MY-011011] [Server] Failed to find valid data directory.",
            LogLevel::Error,
            "mysql: [ERROR] is the one line that should be red",
        ),
        (
            "2026-09-05T18:27:06.03Z 0 [Note] [MY-010116] [Server] a note",
            LogLevel::Info,
            "mysql: [Note] is the informational tier",
        ),
        (
            "2026-09-05T18:27:06.03Z 0 [MY-010116] [Server] no severity group",
            LogLevel::Info,
            "mysql: message code in the first group is not a severity",
        ),
        (
            "[Sat Sep 05 17:48:09.240032 2026] [mpm_winnt:notice] [pid 17808:tid 388] AH00354: Child: Starting 64 worker threads.",
            LogLevel::Notice,
            "apache: :notice",
        ),
        (
            "[Sat Sep 05 17:48:09.236562 2026] [ssl:warn] [pid 17808:tid 388] AH01873: Init: Session Cache is not configured",
            LogLevel::Warn,
            "apache: :warn",
        ),
        (
            "[Sat Sep 05 17:48:09.234505 2026] [core:warn] [pid 17808:tid 388] AH00098: pid file overwritten -- Unclean shutdown?",
            LogLevel::Warn,
            "apache: :warn from core",
        ),
        (
            "[Mon Jun 01 02:24:54.822469 2026] [proxy:error] [pid 10936:tid 1056] AH00898: DNS lookup failure",
            LogLevel::Error,
            "apache: :error",
        ),
        (
            "[Fri Sep 05 18:27:06 2026] [core:info] [pid 123] AH00096: something",
            LogLevel::Info,
            "apache: :info",
        ),
        (
            "[Fri Sep 05 18:27:06 2026] [core:debug] [pid 123] some detail",
            LogLevel::Debug,
            "apache: :debug",
        ),
        (
            "[Fri Sep 05 18:27:06 2026] [core:trace3] [pid 123] very fine detail",
            LogLevel::Debug,
            "apache: trace1-8 collapse to debug",
        ),
        (
            "[Fri Sep 05 18:27:06 2026] [error] [client 1.2.3.4] 2.2-style tag without a module",
            LogLevel::Error,
            "apache 2.2: colon-free severity tag",
        ),
        (
            "[Fri Sep 05 18:27:06 2026] [pid 123:tid 456] tag missing entirely",
            LogLevel::Info,
            "apache: 'tid 456' after the colon is not a severity",
        ),
        (
            "2026/09/05 18:27:06 [notice] 123#456: using the \"select\" event method",
            LogLevel::Notice,
            "nginx: [notice]",
        ),
        (
            "2026/09/05 18:27:06 [info] 123#456: something informational",
            LogLevel::Info,
            "nginx: [info]",
        ),
        (
            "2026/09/05 18:27:06 [warn] 123#456: conflicting server name",
            LogLevel::Warn,
            "nginx: [warn]",
        ),
        (
            "2026/09/05 18:27:06 [error] 123#456: open() failed (2: No such file)",
            LogLevel::Error,
            "nginx: [error]",
        ),
        (
            "2026/09/05 18:27:06 [crit] 123#456: accept4() failed",
            LogLevel::Error,
            "nginx: [crit] collapses to error",
        ),
        (
            "2026/09/05 18:27:06 [alert] 123#456: worker process exited on signal 11",
            LogLevel::Error,
            "nginx: [alert] collapses to error",
        ),
        (
            "2026/09/05 18:27:06 [emerg] 123#456: bind() to 0.0.0.0:8080 failed (10013)",
            LogLevel::Error,
            "nginx: [emerg] collapses to error",
        ),
        (
            "2026/09/05 18:27:06 [debug] 123#456: epoll add event",
            LogLevel::Debug,
            "nginx: [debug]",
        ),
        (
            "123:M 05 Sep 2026 18:27:06.123 * Ready to accept connections tcp",
            LogLevel::Notice,
            "redis: '*' is notice",
        ),
        (
            "123:M 05 Sep 2026 18:27:06.123 # WARNING Memory overcommit must be enabled!",
            LogLevel::Warn,
            "redis: '#' is warning",
        ),
        (
            "123:M 05 Sep 2026 18:27:06.123 - DB saved on disk",
            LogLevel::Info,
            "redis: '-' is verbose",
        ),
        (
            "123:M 05 Sep 2026 18:27:06.123 . a debug detail",
            LogLevel::Debug,
            "redis: '.' is debug",
        ),
        (
            "123:C 05 Sep 2026 18:27:06.123 * Redis version=7.2.4, bits=64, just started",
            LogLevel::Notice,
            "redis: the child (C) role is accepted too",
        ),
        (
            "123:M 05 Sep 2026 18:27:06.123 * Saving * to * with # markers in the message",
            LogLevel::Notice,
            "redis: markers inside the message are not re-read",
        ),
        (
            "                _._                                                  ",
            LogLevel::Info,
            "redis: the startup banner is neutral, not red",
        ),
        (
            "[05-Sep-2026 18:27:06] NOTICE: fpm is running, pid 4242",
            LogLevel::Notice,
            "php-fpm: NOTICE:",
        ),
        (
            "[05-Sep-2026 18:27:06] ERROR: unable to bind listening socket for '127.0.0.1:9000'",
            LogLevel::Error,
            "php-fpm: ERROR:",
        ),
        (
            "[05-Sep-2026 18:27:06] WARNING: [pool www] child 7 exited on signal 11",
            LogLevel::Warn,
            "php-fpm: WARNING:",
        ),
        (
            "[warn] a plainer tool's bare severity prefix",
            LogLevel::Warn,
            "bare [warn] prefix",
        ),
        (
            "2026-09-05T18:27:06.123456Z  INFO kaarrot_pool::worker: spawned php-cgi on 9001",
            LogLevel::Info,
            "tracing: INFO (note the padding to five columns)",
        ),
        (
            "2026-09-05T18:27:06.123456Z ERROR kaarrot_pool::worker: worker exited with status 1",
            LogLevel::Error,
            "tracing: ERROR",
        ),
        (
            "2026-09-05T18:27:06.123456Z  WARN kaarrot_pool::pool: pool below minimum size",
            LogLevel::Warn,
            "tracing: WARN",
        ),
        (
            "2026-09-05T18:27:06.123456Z DEBUG kaarrot_pool::pool: maintenance tick",
            LogLevel::Debug,
            "tracing: DEBUG",
        ),
        (
            "2026-09-05T18:27:06.123456Z TRACE kaarrot_pool::pool: detail",
            LogLevel::Debug,
            "tracing: TRACE collapses to debug",
        ),
        (
            "2026-09-05T18:27:06.123456Z  INFO kaarrot_pool::worker: php said [error] in its output",
            LogLevel::Info,
            "tracing wins over mysql: a bracket inside the message is not a severity group",
        ),
        ("   ERROR  Connection refused.", LogLevel::Error, "laravel: ERROR badge"),
        ("   WARN  Job attempts exceeded.", LogLevel::Warn, "laravel: WARN badge"),
        (
            "   INFO  Processing jobs from the [default] queue.",
            LogLevel::Info,
            "laravel: INFO badge; the [default] bracket is not read",
        ),
        (
            "   INFO  Processing jobs from the [error] queue.",
            LogLevel::Info,
            "laravel: a severity-looking bracket in the message cannot raise the level",
        ),
        ("   ERROR", LogLevel::Info, "laravel: a badge with no message is not claimed"),
        ("ERROR: not a badge", LogLevel::Info, "laravel: colon form is not the badge shape"),
        (
            "Error  lowercase is not a badge",
            LogLevel::Info,
            "laravel: only the uppercase badge counts",
        ),
        (
            "[2026-10-21 10:00:00] local.ERROR: SQLSTATE[HY000] [2002] Connection refused",
            LogLevel::Error,
            "laravel log: channel.ERROR",
        ),
        (
            "[2026-10-21 10:00:00] production.WARNING: slow query",
            LogLevel::Warn,
            "laravel log: channel.WARNING",
        ),
        (
            "[2026-10-21 10:00:00] local.INFO: sent [error] report",
            LogLevel::Info,
            "laravel log: a bracketed word in the message is not read",
        ),
        (
            "[2026-10-21 10:00:00][a1b2c3] Failed:     App\\Jobs\\SendMail",
            LogLevel::Error,
            "laravel 8/9 worker: Failed:",
        ),
        (
            "[2026-10-21 10:00:00][a1b2c3] Processing: App\\Jobs\\SendMail",
            LogLevel::Info,
            "laravel 8/9 worker: Processing: is neutral",
        ),
        (
            "  2026-10-21 10:00:00 App\\Jobs\\SendMail ........................ 4.1ms FAIL",
            LogLevel::Error,
            "laravel job: FAIL",
        ),
        (
            "  2026-10-21 10:00:00 App\\Jobs\\SendMail ........................ 12.3ms DONE",
            LogLevel::Info,
            "laravel job: DONE is neutral",
        ),
        (
            "  2026-10-21 10:00:00 App\\Jobs\\SendMail ........................ RUNNING",
            LogLevel::Info,
            "laravel job: RUNNING is neutral",
        ),
        (
            "  2026-10-21 10:00:00 Running ['artisan' reports:send] ........ 8ms FAIL",
            LogLevel::Error,
            "laravel schedule: FAIL",
        ),
        (
            "PHP Fatal error:  Uncaught Exception: boom in /app/x.php:3",
            LogLevel::Error,
            "php cli: PHP Fatal error:",
        ),
        (
            "PHP Parse error:  syntax error, unexpected end of file in /app/x.php on line 9",
            LogLevel::Error,
            "php cli: PHP Parse error:",
        ),
        (
            "PHP Warning:  Undefined variable $x in /app/x.php on line 4",
            LogLevel::Warn,
            "php cli: PHP Warning:",
        ),
        (
            "PHP Notice:  Undefined index in /app/x.php on line 5",
            LogLevel::Notice,
            "php cli: PHP Notice:",
        ),
        (
            "PHP Deprecated:  Return type should be compatible in /app/x.php on line 6",
            LogLevel::Notice,
            "php cli: PHP Deprecated:",
        ),
        (
            "[21-Oct-2026 10:00:00 UTC] PHP Warning:  Undefined variable $x in /app/x.php on line 4",
            LogLevel::Warn,
            "php cli: error_log timestamp prefix",
        ),
        (
            "Fatal error: Uncaught Error: Call to undefined function foo() in /app/x.php:3",
            LogLevel::Error,
            "php cli: display_errors form",
        ),
        (
            "Warning: Undefined variable $x in /app/x.php on line 4",
            LogLevel::Warn,
            "php cli: display_errors warning",
        ),
        ("PHP Stack trace:", LogLevel::Info, "php cli: 'Stack trace' is not an error class"),
        (
            "PHP Warning:no space after the colon",
            LogLevel::Info,
            "php cli: the colon must be followed by whitespace",
        ),
        (
            "[21-Oct-2026 10:00:00 UTC] something else entirely",
            LogLevel::Info,
            "php cli: a bracketed timestamp alone is not claimed",
        ),
        (
            "",
            LogLevel::Info,
            "empty line",
        ),
        (
            "Something with no severity field at all",
            LogLevel::Info,
            "unstructured line",
        ),
        (
            "2026/09/05 18:27:06 [http] starting on [::]:8025",
            LogLevel::Info,
            "mailpit: a bracket group that is not a severity",
        ),
        (
            "error_log = C:/logs/php_error.log",
            LogLevel::Info,
            "the word 'error' outside a severity position must not turn a line red",
        ),
        (
            "The PHP Warning: shown above is harmless",
            LogLevel::Info,
            "unstructured text is neutral even when it names a level",
        ),
        (
            "[Not A Level] leading bracket that is not a severity",
            LogLevel::Info,
            "unknown bracket group falls through",
        ),
        (
            "[unterminated bracket",
            LogLevel::Info,
            "malformed input cannot panic or guess",
        ),
    ];

    #[test]
    fn classifier_table() {
        for (line, want, why) in TABLE {
            assert_eq!(classify(line), *want, "{why}\n  line: {line}");
        }
    }

    #[test]
    fn nothing_ever_defaults_to_error() {
        for (line, want, why) in TABLE {
            if *want != LogLevel::Error {
                assert_ne!(classify(line), LogLevel::Error, "{why}\n  line: {line}");
            }
        }
    }

    #[test]
    fn parsers_only_claim_their_own_format() {
        let mysql_line = "2026-09-05T18:27:06.03Z 0 [ERROR] [MY-011011] [Server] boom";
        let apache_line = "[Sat Sep 05 17:48:09.240032 2026] [ssl:warn] [pid 1:tid 2] hint";
        let nginx_line = "2026/09/05 18:27:06 [emerg] 1#2: bind() failed";
        let redis_line = "1:M 05 Sep 2026 18:27:06.123 # WARNING overcommit";
        let tracing_line = "2026-09-05T18:27:06.123456Z  WARN kaarrot_pool::pool: below minimum";

        assert_eq!(tracing_fmt(tracing_line), Some(LogLevel::Warn));
        assert_eq!(tracing_fmt(mysql_line), None, "connection id is not a level");
        assert_eq!(mysql(tracing_line), None, "no bracket group to read");

        assert_eq!(mysql(mysql_line), Some(LogLevel::Error));
        assert_eq!(mysql(apache_line), None);
        assert_eq!(mysql(nginx_line), None);

        assert_eq!(apache(apache_line), Some(LogLevel::Warn));
        assert_eq!(apache(mysql_line), None);
        assert_eq!(apache(nginx_line), None);

        assert_eq!(nginx(nginx_line), Some(LogLevel::Error));
        assert_eq!(nginx(mysql_line), None);
        assert_eq!(nginx(apache_line), None);

        assert_eq!(redis(redis_line), Some(LogLevel::Warn));
        assert_eq!(redis(mysql_line), None);
        assert_eq!(redis(apache_line), None);
        assert_eq!(redis(nginx_line), None);
    }

    #[test]
    fn laravel_and_php_parsers_leave_server_formats_alone() {
        let server_lines = [
            "2026-09-05T18:27:06.03Z 0 [ERROR] [MY-011011] [Server] boom",
            "[Sat Sep 05 17:48:09.240032 2026] [ssl:warn] [pid 1:tid 2] hint",
            "2026/09/05 18:27:06 [emerg] 1#2: bind() failed",
            "1:M 05 Sep 2026 18:27:06.123 # WARNING overcommit",
            "2026-09-05T18:27:06.123456Z  WARN kaarrot_pool::pool: below minimum",
            "[05-Sep-2026 18:27:06] ERROR: unable to bind listening socket",
            "[warn] a plainer tool's bare severity prefix",
        ];
        for line in server_lines {
            assert_eq!(laravel_console(line), None, "{line}");
            assert_eq!(laravel_log(line), None, "{line}");
            assert_eq!(laravel_job(line), None, "{line}");
            assert_eq!(php_cli(line), None, "{line}");
        }
    }

    #[test]
    fn laravel_parsers_decline_each_others_lines() {
        let console = "   ERROR  Connection refused.";
        let log = "[2026-10-21 10:00:00] local.ERROR: boom";
        let job = "  2026-10-21 10:00:00 App\\Jobs\\X ........ 4ms FAIL";
        let php = "PHP Fatal error:  Uncaught Exception";
        assert_eq!(laravel_console(log), None);
        assert_eq!(laravel_console(job), None);
        assert_eq!(laravel_console(php), None);
        assert_eq!(laravel_log(console), None);
        assert_eq!(laravel_log(job), None);
        assert_eq!(laravel_job(log), None);
        assert_eq!(laravel_job(console), None);
        assert_eq!(php_cli(console), None);
        assert_eq!(php_cli(job), None);
    }

    #[test]
    fn php_error_class_matching_is_case_insensitive_and_closed() {
        assert_eq!(classify("PHP warning:  x"), LogLevel::Warn);
        assert_eq!(classify("PHP FATAL ERROR:  x"), LogLevel::Error);
        assert_eq!(classify("PHP Whatever:  x"), LogLevel::Info);
        assert_eq!(classify("PHP "), LogLevel::Info);
        assert_eq!(classify("PHP"), LogLevel::Info);
    }

    #[test]
    fn laravel_and_php_multi_byte_and_truncated_text_is_safe() {
        assert_eq!(classify("   ERROR  café — naïve ✔"), LogLevel::Error);
        assert_eq!(classify("PHP Warning:  ünïcödé ✔"), LogLevel::Warn);
        assert_eq!(
            classify("[2026-10-21 10:00:00] local.ERROR: ✔"),
            LogLevel::Error
        );
        assert_eq!(classify("[2026-10-21 10:00:00"), LogLevel::Info);
        assert_eq!(classify("[2026-10-21 10:00:00]"), LogLevel::Info);
        assert_eq!(classify("✔ 2026-10-21 10:00:00 FAIL"), LogLevel::Info);
    }

    #[test]
    fn severity_matching_is_case_insensitive() {
        for tag in ["ERROR", "error", "Error", "eRRoR"] {
            let line = format!("2026-09-05T18:27:06.03Z 0 [{tag}] [MY-1] [Server] x");
            assert_eq!(classify(&line), LogLevel::Error, "{tag}");
        }
    }

    #[test]
    fn multi_byte_text_around_a_bracket_group_is_safe() {
        let line = "2026-09-05T18:27:06.03Z 0 [Warning] [MY-1] [Server] café — naïve ✔";
        assert_eq!(classify(line), LogLevel::Warn);
        assert_eq!(classify("2026/09/05 18:27:06 [error] 1#2: ✔ ünïcödé"), LogLevel::Error);
    }

    #[test]
    fn level_word_rejects_non_severities() {
        assert_eq!(level_word("Server"), None);
        assert_eq!(level_word("MY-010116"), None);
        assert_eq!(level_word("InnoDB"), None);
        assert_eq!(level_word("http"), None);
        assert_eq!(level_word(""), None);
        assert_eq!(level_word("   "), None);
        assert_eq!(level_word("  warn  "), Some(LogLevel::Warn));
    }

    #[test]
    fn first_bracket_splits_and_survives_malformed_input() {
        assert_eq!(first_bracket("[a] rest"), Some(("a", " rest")));
        assert_eq!(first_bracket("pre [a] rest"), Some(("a", " rest")));
        assert_eq!(first_bracket("[] rest"), Some(("", " rest")));
        assert_eq!(first_bracket("[unterminated"), None);
        assert_eq!(first_bracket("no brackets"), None);
        assert_eq!(first_bracket(""), None);
    }

    #[test]
    fn has_shape_is_a_prefix_test_over_digits_and_literals() {
        assert!(has_shape("2026-09-05T18:27:06.03Z 0 [x]", "dddd-dd-ddTdd:dd:dd"));
        assert!(has_shape("2026/09/05 18:27:06 [x]", "dddd/dd/dd dd:dd:dd"));
        assert!(!has_shape("2026/09/05 18:27:06", "dddd-dd-ddTdd:dd:dd"));
        assert!(!has_shape("202-09-05T18:27:06", "dddd-dd-ddTdd:dd:dd"));
        assert!(!has_shape("2026-09", "dddd-dd-ddTdd:dd:dd"));
        assert!(has_shape("", ""));
    }
}
