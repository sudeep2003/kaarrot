use std::path::Path;

use kaarrot_core::domain::service_directives::{file_ext, OverrideDialect};

#[must_use]
pub fn render_redis_conf(port: u16, datadir: &Path, logfile: &Path) -> String {
    let dir = quote_conf_path(datadir);
    let log = quote_conf_path(logfile);
    format!(
        "# Managed by Kaarrot — do not edit by hand.\n\
         # Local development cache (Valkey, Redis-compatible).\n\
         bind 127.0.0.1\n\
         protected-mode yes\n\
         port {port}\n\
         daemonize no\n\
         dir {dir}\n\
         logfile {log}\n\
         appendonly no\n\
         save \"\"\n"
    )
}

pub(crate) fn quote_conf_path(p: &Path) -> String {
    let s = p.display().to_string();
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

#[must_use]
pub fn render_my_cnf(
    port: u16,
    datadir: &Path,
    socket: &Path,
    log_path: &Path,
    init_file: &Path,
) -> String {
    let dir = quote_conf_path(datadir);
    let sock = quote_conf_path(socket);
    let log = quote_conf_path(log_path);
    let pid = quote_conf_path(&datadir.join("mysqld.pid"));
    let init = quote_conf_path(init_file);
    format!(
        "# Managed by Kaarrot — do not edit by hand.\n\
         # Local development database (MySQL / MariaDB).\n\
         [mysqld]\n\
         bind-address = 127.0.0.1\n\
         loose-mysqlx-bind-address = 127.0.0.1\n\
         skip-name-resolve\n\
         port = {port}\n\
         datadir = {dir}\n\
         socket = {sock}\n\
         pid-file = {pid}\n\
         log-error = {log}\n\
         init-file = {init}\n\
         secure-file-priv = NULL\n\
         local-infile = 0\n"
    )
}

#[must_use]
pub fn render_my_bootstrap_sql() -> &'static str {
    "-- Managed by Kaarrot — do not edit by hand.\n\
     -- Make passwordless root reachable over TCP loopback (apps use DB_HOST=127.0.0.1).\n\
     CREATE USER IF NOT EXISTS 'root'@'127.0.0.1' IDENTIFIED BY '';\n\
     GRANT ALL PRIVILEGES ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION;\n"
}

#[must_use]
pub fn render_postgresql_conf(port: u16, datadir: &Path, preload_libraries: &[&str]) -> String {
    let hba = quote_pg_string(&datadir.join("pg_hba.conf").display().to_string());
    let ident = quote_pg_string(&datadir.join("pg_ident.conf").display().to_string());
    let preload = render_preload_line(preload_libraries);
    format!(
        "# Managed by Kaarrot — do not edit by hand.\n\
         # Local development database (PostgreSQL).\n\
         listen_addresses = '127.0.0.1'\n\
         port = {port}\n\
         unix_socket_directories = ''\n\
         logging_collector = off\n\
         {preload}\
         hba_file = {hba}\n\
         ident_file = {ident}\n"
    )
}

fn render_preload_line(libraries: &[&str]) -> String {
    if libraries.is_empty() {
        return String::new();
    }
    let value = quote_pg_string(&libraries.join(","));
    format!("shared_preload_libraries = {value}\n")
}

fn quote_pg_string(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[must_use]
pub fn render_include_lines(dialect: OverrideDialect, confd_dir: &Path) -> String {
    match dialect {
        OverrideDialect::MyCnf => format!("!includedir {}\n", confd_dir.display()),
        OverrideDialect::PostgresConf => {
            let dir = quote_pg_string(&confd_dir.display().to_string());
            format!("include_dir {dir}\n")
        }
        OverrideDialect::RedisConf => {
            let ext = file_ext(dialect);
            let managed = quote_conf_path(&confd_dir.join(format!("10-kaarrot.{ext}")));
            let local = quote_conf_path(&confd_dir.join(format!("50-local.{ext}")));
            format!("include {managed}\ninclude {local}\n")
        }
    }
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
    use std::path::PathBuf;

    fn quoted_child(base: &str, leaf: &str) -> String {
        quote_conf_path(&PathBuf::from(base).join(leaf))
    }

    fn pg_quoted_child(base: &str, leaf: &str) -> String {
        quote_pg_string(&PathBuf::from(base).join(leaf).display().to_string())
    }

    #[test]
    fn redis_conf_is_loopback_only_and_foreground() {
        let conf = render_redis_conf(
            6379,
            &PathBuf::from("/data/redis"),
            &PathBuf::from("/log/redis.log"),
        );
        assert!(conf.contains("bind 127.0.0.1"));
        assert!(!conf.contains("0.0.0.0"));
        assert!(conf.contains("protected-mode yes"));
        assert!(conf.contains("daemonize no"), "must run in foreground");
        assert!(!conf.contains("requirepass"), "no password");
        assert!(conf.contains("port 6379"));
        assert!(conf.contains("dir \"/data/redis\""));
        assert!(conf.contains("logfile \"/log/redis.log\""));
    }

    #[test]
    fn redis_conf_quotes_paths_with_spaces() {
        let conf = render_redis_conf(
            6379,
            &PathBuf::from("/Users/a b/Library/Application Support/kaarrot"),
            &PathBuf::from("/Users/a b/log.log"),
        );
        assert!(
            conf.contains("dir \"/Users/a b/Library/Application Support/kaarrot\""),
            "spaced path must be quoted intact: {conf}"
        );
    }

    #[test]
    fn redis_conf_honours_custom_port() {
        let conf = render_redis_conf(6380, &PathBuf::from("/d"), &PathBuf::from("/l.log"));
        assert!(conf.contains("port 6380"));
    }

    #[test]
    fn my_cnf_is_loopback_only_no_password() {
        let conf = render_my_cnf(
            3306,
            &PathBuf::from("/data/mysql"),
            &PathBuf::from("/run/mysql.sock"),
            &PathBuf::from("/log/mysql.log"),
            &PathBuf::from("/cfg/mysql-init.sql"),
        );
        assert!(conf.contains("[mysqld]"));
        assert!(conf.contains("bind-address = 127.0.0.1"));
        assert!(!conf.contains("0.0.0.0"));
        assert!(conf.contains("port = 3306"));
        assert!(conf.contains("datadir = \"/data/mysql\""));
        assert!(conf.contains("socket = \"/run/mysql.sock\""));
        assert!(conf.contains("log-error = \"/log/mysql.log\""));
        assert!(conf.contains(&format!(
            "pid-file = {}",
            quoted_child("/data/mysql", "mysqld.pid")
        )));
        assert!(conf.contains("init-file = \"/cfg/mysql-init.sql\""));
        assert!(!conf.to_lowercase().contains("password"));
        assert!(conf.contains("secure-file-priv = NULL"), "{conf}");
        assert!(conf.contains("local-infile = 0"), "{conf}");
    }

    #[test]
    fn my_cnf_quotes_paths_with_spaces() {
        let conf = render_my_cnf(
            3306,
            &PathBuf::from("/Users/a b/Library/Application Support/kaarrot/data"),
            &PathBuf::from("/run/u/mysql.sock"),
            &PathBuf::from("/Users/a b/log.log"),
            &PathBuf::from("/Users/a b/mysql-init.sql"),
        );
        assert!(
            conf.contains("datadir = \"/Users/a b/Library/Application Support/kaarrot/data\""),
            "spaced datadir must be quoted intact: {conf}"
        );
        assert!(
            conf.contains("init-file = \"/Users/a b/mysql-init.sql\""),
            "spaced init-file path must be quoted intact: {conf}"
        );
    }

    #[test]
    fn my_bootstrap_sql_grants_passwordless_root_over_tcp_loopback() {
        let sql = render_my_bootstrap_sql();
        assert!(sql.contains("CREATE USER IF NOT EXISTS 'root'@'127.0.0.1' IDENTIFIED BY '';"));
        assert!(
            sql.contains("GRANT ALL PRIVILEGES ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION;")
        );
        assert!(
            !sql.contains("::1"),
            "no IPv6-loopback account (listener is IPv4-only)"
        );
        for line in sql.lines() {
            if line.trim_start().starts_with("CREATE USER") {
                assert!(line.contains("IF NOT EXISTS"), "non-idempotent: {line}");
            }
        }
        for line in sql.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with("--") {
                continue;
            }
            assert!(
                t.ends_with(';'),
                "statement not single-line/terminated: {line}"
            );
        }
    }

    #[test]
    fn postgresql_conf_is_loopback_tcp_only() {
        let conf = render_postgresql_conf(5432, &PathBuf::from("/data/pg/data-17"), &[]);
        assert!(conf.contains("listen_addresses = '127.0.0.1'"));
        assert!(!conf.contains("0.0.0.0"));
        assert!(conf.contains("port = 5432"));
        assert!(conf.contains("unix_socket_directories = ''"));
        assert!(conf.contains("logging_collector = off"));
        assert!(conf.contains(&format!(
            "hba_file = {}",
            pg_quoted_child("/data/pg/data-17", "pg_hba.conf")
        )));
        assert!(conf.contains(&format!(
            "ident_file = {}",
            pg_quoted_child("/data/pg/data-17", "pg_ident.conf")
        )));
    }

    #[test]
    fn postgresql_conf_escapes_single_quotes_in_paths() {
        let conf = render_postgresql_conf(5432, &PathBuf::from("/data/o'brien/data-17"), &[]);
        let expected = pg_quoted_child("/data/o'brien/data-17", "pg_hba.conf");
        assert!(
            expected.contains("o''brien"),
            "the shim itself must still double the quote: {expected}"
        );
        assert!(
            conf.contains(&format!("hba_file = {expected}")),
            "single quote must be doubled: {conf}"
        );
    }

    #[test]
    fn postgresql_conf_omits_preload_line_when_no_libraries() {
        let conf = render_postgresql_conf(5432, &PathBuf::from("/data/pg/data-17"), &[]);
        assert!(
            !conf.contains("shared_preload_libraries"),
            "base install must get no preload line: {conf}"
        );
    }

    #[test]
    fn postgresql_conf_emits_preload_line_when_libraries_present() {
        let conf =
            render_postgresql_conf(5432, &PathBuf::from("/data/pg/data-17"), &["timescaledb"]);
        assert!(
            conf.contains("shared_preload_libraries = 'timescaledb'"),
            "preload line must be present and quoted: {conf}"
        );
    }

    #[test]
    fn postgresql_conf_joins_preload_libraries_in_order() {
        let conf = render_postgresql_conf(
            5432,
            &PathBuf::from("/data/pg/data-17"),
            &["timescaledb", "pg_stat_statements"],
        );
        assert!(
            conf.contains("shared_preload_libraries = 'timescaledb,pg_stat_statements'"),
            "libraries must be comma-joined in order: {conf}"
        );
    }

    #[test]
    fn include_lines_use_each_dialect_native_directive() {
        let confd = PathBuf::from("/s/services/mysql/conf.d");
        assert_eq!(
            render_include_lines(OverrideDialect::MyCnf, &confd),
            "!includedir /s/services/mysql/conf.d\n"
        );
        assert_eq!(
            render_include_lines(OverrideDialect::PostgresConf, &confd),
            "include_dir '/s/services/mysql/conf.d'\n"
        );
    }

    #[test]
    fn redis_include_lines_name_both_files_local_last() {
        let base = "/s/services/redis/conf.d";
        let confd = PathBuf::from(base);
        assert_eq!(
            render_include_lines(OverrideDialect::RedisConf, &confd),
            format!(
                "include {}\ninclude {}\n",
                quoted_child(base, "10-kaarrot.conf"),
                quoted_child(base, "50-local.conf"),
            )
        );
    }

    #[test]
    fn include_lines_carry_spaced_paths_intact() {
        let base = "/Users/a b/Library/Application Support/kaarrot/services/x/conf.d";
        let confd = PathBuf::from(base);
        assert_eq!(
            render_include_lines(OverrideDialect::MyCnf, &confd),
            format!("!includedir {base}\n")
        );
        assert_eq!(
            render_include_lines(OverrideDialect::PostgresConf, &confd),
            format!("include_dir '{base}'\n")
        );
        assert_eq!(
            render_include_lines(OverrideDialect::RedisConf, &confd),
            format!(
                "include {}\ninclude {}\n",
                quoted_child(base, "10-kaarrot.conf"),
                quoted_child(base, "50-local.conf"),
            )
        );
    }

    #[test]
    fn postgres_include_line_escapes_single_quotes_in_the_path() {
        let confd = PathBuf::from("/data/o'brien/conf.d");
        assert_eq!(
            render_include_lines(OverrideDialect::PostgresConf, &confd),
            "include_dir '/data/o''brien/conf.d'\n"
        );
    }
}
